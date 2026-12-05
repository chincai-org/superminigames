//! The seam between one connection and one lobby (T3.4, T3.5, SRV-7, SRV-12, T-SRV-7).
//!
//! A connection task knows three things: how to decode, how to bound its outbound
//! queue, and that somewhere behind a trait a lobby is subscribed to a live engine
//! actor. Everything lobby-shaped — the directory, the matchmaker, the engine
//! handle, the mapping from [`EngineEvent`] to [`ServerMessage`] — is
//! [`LobbyHost`], which T3.5 implements (`lobby::host`).
//!
//! T3.4 defines the trait because the gateway is not correct without it: the two
//! bounds SRV-7 and SRV-12 ask for live on this seam. SRV-7 needs an outbound
//! queue the *host* can fill without waiting ([`Outbound::try_send`]), so a stalled
//! client can never block the engine's event pump, and SRV-12 needs a command
//! dispatch that answers `ServerBusy` instead of dropping a command
//! ([`LobbyHost::dispatch`]).
//!
//! [`EngineEvent`]: superminigames_engine::actor::EngineEvent

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::body::Bytes;
use tokio::sync::Notify;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;

use superminigames_core::ids::PlayerId;
use superminigames_protocol::ClientMessage;
use superminigames_protocol::ErrorCode;

use crate::http::error::ApiError;

/// The number of messages one connection may buffer before it is slow (SRV-7).
///
/// Small on purpose: the queue exists to absorb one engine tick's worth of
/// messages, not to hold a backlog. A client that cannot keep up with a handful of
/// messages has already fallen behind LAT-2's budget, and the socket's own write
/// buffer retains the bytes it has not written yet.
pub const OUTBOUND_CAPACITY: usize = 64;

/// The reason a connection is torn down before it has sent anything (SRV-11).
///
/// The upgrade handler answers with an HTTP status rather than a close code, so
/// the client learns why without a successful upgrade.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AttachError {
    /// The account is already seated in a lobby, or has no lobby yet and asked to
    /// enter a second one (SRV-11).
    #[error("the player is already in a lobby")]
    AlreadyIn,
    /// The server is at its live-match limit (PERF-7).
    #[error("the server is busy")]
    Busy,
    /// The lobby handle is gone; the client must reload (LOB-11).
    #[error("the lobby is gone")]
    Gone,
    /// The account already holds its maximum number of connections (SEC-9).
    #[error("too many connections for this account")]
    TooManyConnections,
}

impl From<AttachError> for ApiError {
    /// The HTTP rejection an attach failure produces (PLAN 3.5, PRO-8).
    fn from(error: AttachError) -> Self {
        match error {
            AttachError::AlreadyIn => ApiError::new(
                ErrorCode::AlreadyInLobby,
                "the player is already in a lobby",
            ),
            AttachError::Busy => {
                ApiError::new(ErrorCode::ServerBusy, "the server is busy, retry shortly")
            }
            AttachError::Gone => {
                ApiError::new(ErrorCode::LobbyNotFound, "the lobby no longer exists")
            }
            AttachError::TooManyConnections => ApiError::new(
                ErrorCode::RateLimited,
                "too many connections for this account",
            ),
        }
    }
}

/// One encoded server frame on its way to one connection (LAT-3, SRV-3, SRV-7).
///
/// The bytes arrive already encoded, so a host can encode once and hand the same
/// buffer to both players of a lobby (LAT-3); `in_round` rides along because only
/// the connection needs it, to pick the SRV-3 ping cadence, and re-decoding the
/// frame to find out would spend the LAT-3 budget twice.
#[derive(Clone, Debug)]
pub struct Frame {
    /// The encoded envelope, ready for the wire (PRO-1).
    pub bytes: Bytes,
    /// `Some(true)` while a round is running, `Some(false)` once it is over, and
    /// `None` for a frame that does not change the cadence (SRV-3).
    pub in_round: Option<bool>,
}

impl Frame {
    /// A frame that does not change the connection's ping cadence.
    pub fn plain(bytes: impl Into<Bytes>) -> Self {
        Self {
            bytes: bytes.into(),
            in_round: None,
        }
    }

    /// A frame that changes the ping cadence, for example `RoundStarting` or
    /// `RoundFinished` (SRV-3, PRO-7).
    pub fn with_phase(bytes: impl Into<Bytes>, in_round: bool) -> Self {
        Self {
            bytes: bytes.into(),
            in_round: Some(in_round),
        }
    }
}

/// Asks a connection to stop with a close code (SRV-7).
///
/// A stalled socket may never drain its queue, so the signal is a
/// [`Notify`] the connection selects on rather than a queue entry it has to read.
#[derive(Debug, Default)]
pub struct SlowSignal {
    notify: Notify,
}

impl SlowSignal {
    /// Await the "this connection is slow" signal (SRV-7).
    ///
    /// [`Notify::notify_one`] stores one permit when nobody is waiting, so a
    /// signal raised between two loop iterations — while the connection is busy
    /// writing the frame that filled the queue — is not lost; the next
    /// `notified` resolves immediately.
    pub async fn wait(&self) {
        self.notify.notified().await;
    }

    /// Raise the signal (SRV-7); called only by [`Outbound::try_send`].
    ///
    /// `notify_one` rather than `notify_waiters`, so the signal survives the gap
    /// between the host refusing the frame and the connection's next `select`.
    fn raise(&self) {
        self.notify.notify_one();
    }
}

/// Which socket a [`LobbyHost`] is being told about (SRV-2, SRV-3, SEC-9).
///
/// An account may hold several connections at once (SEC-9 caps them), so a
/// `PlayerId` alone cannot name the one that went away: a detach has to release
/// *that* queue and leave its siblings open. The value is a tag minted with the
/// queue; nothing decides anything from its magnitude, only from equality with
/// the tag the connection carries (`ARC-7` is an engine rule about scheduling).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectionId(u64);

/// The tag source for [`ConnectionId`]; `Relaxed` because the value is a name.
static NEXT_CONNECTION: AtomicU64 = AtomicU64::new(1);

/// The bounded, non-blocking outbound half of one connection (SRV-7, ARC-8).
///
/// The host fans a message out by cloning this handle and calling
/// [`Outbound::try_send`], which never awaits: a full queue marks the connection
/// slow and returns `false` instead of blocking the engine's event pump
/// (T-SRV-7: "the engine is never blocked"). Both the queue and the connection
/// that owns it are bounded, so a client that stops reading is disconnected
/// rather than buffered.
#[derive(Clone, Debug)]
pub struct Outbound {
    id: ConnectionId,
    queue: mpsc::Sender<Frame>,
    slow: Arc<SlowSignal>,
}

impl Outbound {
    /// A queue of `capacity` frames plus the receiver and signal that drain it.
    ///
    /// The pair is created by the *connection*, not by the host: a host that could
    /// mint an [`Outbound`] on its own could also register one that nobody drains,
    /// which is exactly the unbounded backlog SRV-7 forbids.
    pub fn bounded(capacity: usize) -> (Self, mpsc::Receiver<Frame>, Arc<SlowSignal>) {
        let (queue, receiver) = mpsc::channel(capacity.max(1));
        let slow = Arc::new(SlowSignal::default());
        let outbound = Self {
            id: ConnectionId(NEXT_CONNECTION.fetch_add(1, Ordering::Relaxed)),
            queue,
            slow: Arc::clone(&slow),
        };
        (outbound, receiver, slow)
    }

    /// The tag that names this connection in a detach (SRV-2, SRV-3).
    ///
    /// Clones share it, so the id a host stored on attach is the id the
    /// connection reports when it goes away.
    pub fn id(&self) -> ConnectionId {
        self.id
    }

    /// Hands over one already-encoded frame, or marks the connection slow
    /// (SRV-7, LAT-3).
    ///
    /// Returns `false` when the frame did not fit. The frame is dropped on
    /// purpose: the connection is being torn down with close code `AWAY`, so
    /// retrying or buffering it would only grow the backlog the cap exists to
    /// prevent.
    #[must_use = "a refused frame means the connection is being disconnected (SRV-7)"]
    pub fn try_send(&self, frame: Frame) -> bool {
        match self.queue.try_send(frame) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                self.slow.raise();
                false
            }
            Err(TrySendError::Closed(_)) => false,
        }
    }

    /// The close signal the connection selects on (SRV-7).
    pub fn slow(&self) -> &Arc<SlowSignal> {
        &self.slow
    }
}

/// The boxed future a [`LobbyHost`] method returns (T3.4).
///
/// Boxed rather than `impl Future` so the trait stays dyn compatible: [`AppState`]
/// holds an `Arc<dyn LobbyHost>`, and T3.5 swaps the real host in without making
/// every handler generic.
///
/// [`AppState`]: crate::http::AppState
pub type HostFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What a connection task needs from the lobby layer (T3.4, T3.5).
///
/// The trait is deliberately small: a connection never reads lobby state, it only
/// forwards one decoded message and reacts to the answer. T3.5 implements it over
/// the lobby directory, the matchmaker and one engine handle per lobby.
pub trait LobbyHost: Send + Sync + 'static {
    /// Names the host in a log line (OBS-1).
    fn name(&self) -> &'static str;

    /// Registers a freshly authenticated connection (SRV-2, SRV-3).
    ///
    /// The host records `outbound` for this player and tells the engine the player
    /// is present (`Command::Connection { connected: true }`, SRV-3), so an
    /// authenticated reconnect resumes the same `PlayerId` (T-SRV-6).
    ///
    /// # Errors
    /// [`AttachError`], which the upgrade handler renders as an HTTP status before
    /// the socket is handed over.
    fn attach(
        &self,
        player: PlayerId,
        outbound: Outbound,
    ) -> HostFuture<'_, Result<(), AttachError>>;

    /// Unregisters `connection` and tells the engine the player left (SRV-3).
    ///
    /// `connection` is what makes the call name one socket: an account may hold
    /// several (SEC-9), and only the last of them means the player is gone, which
    /// is how SRV-2 keeps a second tab from looking like a disconnect.
    ///
    /// A connection registers in `attach` before the WebSocket handshake
    /// completes, so three exits have to undo it and exactly one of them runs:
    ///
    /// * the awaited call at the end of the connection's serve loop, which is
    ///   every normal ending — peer close, lost peer, slow client, protocol error,
    ///   the lobby going away;
    /// * the `DetachOnDrop` guard in the upgrade task, if that task panics or is
    ///   aborted before it reaches the call above;
    /// * the upgrade handler's `on_failed_upgrade` callback, when axum's own
    ///   handshake task fails and the socket callback never runs at all.
    ///
    /// Telling the engine is best effort (SRV-12): a full inbox refuses the
    /// notification rather than blocking the socket task, and the seat is then
    /// recovered only by the idle timeout (LOB-16), not immediately.
    fn detach(&self, player: PlayerId, connection: ConnectionId) -> HostFuture<'_, ()>;

    /// Forwards one decoded client message (SRV-6, SRV-12).
    ///
    /// `lag_credit_ms` is the server's own measurement (LAT-7); a client-supplied
    /// value never reaches this argument (T-LAT-4). A full engine inbox is
    /// answered with `ServerBusy` rather than dropped (SRV-12).
    ///
    /// # Errors
    /// The [`ApiError`] to report to this caller, for example `not_in_lobby`,
    /// `rate_limited` or `invalid_join_code`.
    fn dispatch(
        &self,
        player: PlayerId,
        message: ClientMessage,
        lag_credit_ms: u32,
    ) -> HostFuture<'_, Result<(), ApiError>>;
}

/// The host a server runs before T3.5 lands (T3.4).
///
/// [`AppState`] needs a `LobbyHost` to build, and until T3.5 lands there is no
/// directory, no matchmaker and no engine handle to attach a connection to.
/// Rejecting every attach keeps that gap explicit instead of silent: the `/ws`
/// route, the origin and session checks, the codec and the bounded queue are all
/// live and testable, and a real client gets a typed `server_busy` rather than a
/// socket that can never receive a message.
///
/// [`AppState`]: crate::http::AppState
#[derive(Debug, Default)]
pub struct Unavailable;

impl LobbyHost for Unavailable {
    fn name(&self) -> &'static str {
        "unavailable"
    }

    fn attach(
        &self,
        _player: PlayerId,
        _outbound: Outbound,
    ) -> HostFuture<'_, Result<(), AttachError>> {
        Box::pin(async { Err(AttachError::Busy) })
    }

    fn detach(&self, _player: PlayerId, _connection: ConnectionId) -> HostFuture<'_, ()> {
        Box::pin(async {})
    }

    fn dispatch(
        &self,
        _player: PlayerId,
        _message: ClientMessage,
        _lag_credit_ms: u32,
    ) -> HostFuture<'_, Result<(), ApiError>> {
        Box::pin(async {
            Err(ApiError::new(
                ErrorCode::ServerBusy,
                "the lobby layer is not available",
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Frame, OUTBOUND_CAPACITY, Outbound};

    /// T-SRV-7 (SRV-7): a full queue stops the connection instead of waiting.
    #[tokio::test]
    async fn t_srv_7_a_full_outbound_queue_marks_the_connection_slow() {
        let (outbound, _receiver, slow) = Outbound::bounded(1);
        // A connection that keeps reading never trips the cap.
        assert!(outbound.try_send(Frame::plain(vec![1])));
        // The single slot is taken, so the next frame is refused without waiting...
        assert!(!outbound.try_send(Frame::plain(vec![2])));
        // ...and the signal is stored, so a connection that is busy writing the
        // frame that filled the queue still sees it on its next `select` (SRV-7).
        tokio::time::timeout(Duration::from_secs(1), slow.wait())
            .await
            .expect("T-SRV-7: a refused frame must stop the connection");
    }

    /// SRV-7: a queue with room, once drained, never signals a disconnect.
    #[tokio::test]
    async fn t_srv_7_a_queue_with_room_keeps_the_connection_alive() {
        let (outbound, mut receiver, slow) = Outbound::bounded(OUTBOUND_CAPACITY);
        assert!(outbound.try_send(Frame::plain(vec![1])));
        assert_eq!(
            receiver.recv().await.map(|frame| frame.bytes),
            Some(vec![1].into())
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(50), slow.wait())
                .await
                .is_err(),
            "SRV-7: a connection that keeps up is not disconnected"
        );
    }
}
