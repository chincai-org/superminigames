//! One WebSocket connection, from the upgrade to the last frame (T3.4).
//!
//! This module owns the whole per-connection budget: it refuses frames the
//! protocol crate rejects, spends the SEC-9 input budget, measures RTT itself
//! (LAT-6), keeps the outbound side bounded (SRV-7), and turns transport silence
//! into the engine's `Command::Connection` (SRV-3). Everything lobby-shaped goes
//! through [`LobbyHost`], which T3.5 implements.
//!
//! Two tasks are not spawned per connection. The socket is split and both halves
//! are driven from one `select!`, so there is exactly one place that decides the
//! connection is over — which matters for SRV-3, where the engine must be told
//! `connected: false` exactly once, on every exit path.
//!
//! [`LobbyHost`]: crate::ws::host::LobbyHost

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::ws::{CloseFrame, Message, WebSocket, close_code};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until};

use superminigames_core::ids::PlayerId;
use superminigames_protocol::error_code::ErrorCode;
use superminigames_protocol::server_msg::ServerMessage;

use crate::http::AppState;
use crate::limits::{INPUT, JoinLimiter, RateLimiter};
use crate::ws::codec;
use crate::ws::host::{ConnectionId, Frame, SlowSignal};
use crate::ws::rtt::{self, RttEwma};

/// The write half of an upgraded socket.
type Sink = SplitSink<WebSocket, Message>;

/// Why a connection ended, for the log line and the close code (PRO-17).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// The peer sent a close frame or dropped the socket (SRV-3).
    Peer,
    /// No frame arrived inside the SRV-3 window.
    Lost,
    /// The peer stopped reading and its bounded queue filled (SRV-7).
    Slow,
    /// The lobby layer is gone, for example the host left (LOB-11).
    HostGone,
    /// A frame this connection must treat as fatal (PRO-2, PRO-10).
    Fatal,
}

impl End {
    /// The close code sent to the peer, when the socket is still writable.
    fn code(self) -> u16 {
        match self {
            End::Peer => close_code::NORMAL,
            End::Lost | End::Slow => close_code::AWAY,
            End::HostGone => close_code::AWAY,
            End::Fatal => close_code::PROTOCOL,
        }
    }

    /// The reason, kept short because the close reason is bounded by the wire.
    fn reason(self) -> &'static str {
        match self {
            End::Peer => "closed",
            End::Lost => "lost",
            End::Slow => "slow",
            End::HostGone => "lobby gone",
            End::Fatal => "protocol error",
        }
    }
}

/// Serves one upgraded socket until it ends (T3.4).
///
/// `queue` and `slow` come from the [`Outbound`] the host registered for this
/// player, so the host's fanout handle is the only writer on this side. The
/// caller has already authenticated the session and resolved `player`; `peer` is
/// the transport address, which SRV-4 needs for its per-IP join budget, and
/// `connection` is the tag of that same [`Outbound`], which the detach below
/// reports so the host releases this socket and not a sibling one (SEC-9).
///
/// [`Outbound`]: crate::ws::host::Outbound
pub async fn serve(
    state: AppState,
    player: PlayerId,
    peer: SocketAddr,
    connection: ConnectionId,
    mut queue: mpsc::Receiver<Frame>,
    slow: Arc<SlowSignal>,
    socket: WebSocket,
) {
    let (mut sink, mut stream) = socket.split();
    let mut limiter = RateLimiter::new(INPUT);
    let mut joins = JoinLimiter::new(peer.ip());
    let mut rtt = RttEwma::new();
    let mut last_frame = Instant::now();
    let mut in_round = false;
    let mut next_ping = last_frame + rtt::PING_HEARTBEAT;
    let mut nonce: u64 = 0;
    // PLAN 1.5 `server_turnaround`: the instant an input frame was read, kept
    // until the frame it provokes has been written. Both halves of the socket are
    // driven from this one loop, so a plain local is enough.
    let mut input_read: Option<Instant> = None;

    let end = loop {
        // `biased` keeps the order deterministic. A slow signal is checked first
        // so a connection that is already being torn down cannot hold the engine's
        // fanout behind one more write (SRV-7, T-SRV-7).
        let now = Instant::now();
        tokio::select! {
            biased;

            () = slow.wait() => break End::Slow,

            frame = queue.recv() => match frame {
                // The host dropped its handle: the lobby is over (LOB-11).
                None => break End::HostGone,
                Some(frame) => {
                    // SRV-3: a phase change switches the ping cadence.
                    if let Some(round) = frame.in_round {
                        in_round = round;
                    }
                    if !write_message(&mut sink, Message::Binary(frame.bytes), &slow).await {
                        break End::Slow;
                    }
                    // PLAN 1.5: the frame just written is the answer to the input
                    // read below, so this closes one server turnaround.
                    if let Some(read) = input_read.take() {
                        state.metrics.observe_server_turnaround(read.elapsed());
                    }
                }
            },

            frame = stream.next() => match frame {
                None => break End::Peer,
                // PRO-10 (T-PRO-5): the socket's size cap is a read bound
                // (PERF-6), so a frame past it never reaches `decode` and its
                // "reject with `MalformedMessage`" answer would be lost. The
                // transport error is therefore answered as a protocol error
                // rather than treated as a dead peer.
                Some(Err(error)) => {
                    // The upgrade hands the socket over as `axum::Error`, so
                    // the transport's own error is one box down (PRO-10).
                    let oversized = error
                        .into_inner()
                        .downcast_ref::<tungstenite::Error>()
                        .is_some_and(|inner| matches!(inner, tungstenite::Error::Capacity(_)));
                    if !oversized {
                        // Any other transport error (reset, TLS alert, bad
                        // framing) is a disconnect, not a protocol answer to
                        // send (SRV-3).
                        break End::Peer;
                    }
                    if !send_error(
                        &mut sink,
                        &slow,
                        ErrorCode::MalformedMessage,
                        "message over 64 KiB",
                    )
                    .await
                    {
                        break End::Slow;
                    }
                    break End::Fatal;
                }
                Some(Ok(message)) => {
                    last_frame = now;
                    match message {
                        Message::Pong(_) => {
                            rtt.pong_received(now);
                        }
                        Message::Ping(_) => {
                            // `tungstenite` answers this already; it still proves
                            // the peer is alive (SRV-3).
                        }
                        Message::Binary(frame) => {
                            // PLAN 1.5: start the turnaround clock for this frame.
                            input_read = Some(now);
                            if !limiter.check_at("input", now) {
                                // SEC-9: the input budget is spent. The frame is
                                // dropped and the player is told, so a scripted
                                // client cannot turn a burst into engine load.
                                // The direct answer below is not a broadcast, so
                                // it ends the turnaround window itself: leaving it
                                // open would charge some later frame's wait to
                                // this rejected input.
                                input_read = None;
                                if !send_error(&mut sink, &slow, ErrorCode::RateLimited, "too many inputs").await {
                                    break End::Slow;
                                }
                            } else {
                                match handle_frame(&state, player, &mut joins, &mut sink, &slow, &rtt, &frame).await {
                                    Ok(FrameOutcome::Dispatched) => {}
                                    Ok(FrameOutcome::Answered) => input_read = None,
                                    Err(end) => break end,
                                }
                            }
                        }
                        // PLAN 3.3: binary frames only. A text frame is a client
                        // bug, and guessing what it meant would be a second wire
                        // format to keep in sync.
                        Message::Text(_) => {
                            if !send_error(&mut sink, &slow, ErrorCode::MalformedMessage, "binary frames only").await {
                                break End::Slow;
                            }
                            break End::Fatal;
                        }
                        Message::Close(_) => break End::Peer,
                    }
                }
            },

            () = sleep_until(next_ping) => {
                // SRV-3: any frame refreshes the window, including the pong this
                // ping is about to provoke, so 15 seconds of silence means the
                // peer stopped answering.
                if last_frame.elapsed() >= rtt::LOST_AFTER {
                    break End::Lost;
                }
                nonce = nonce.wrapping_add(1);
                let payload = Bytes::copy_from_slice(&nonce.to_le_bytes());
                // A ping carries no application data; a failure to write it is a
                // dead socket (SRV-7).
                if !write_message(&mut sink, Message::Ping(payload), &slow).await {
                    break End::Slow;
                }
                rtt.ping_sent(now);
                let cadence = if in_round { rtt::PING_IN_ROUND } else { rtt::PING_HEARTBEAT };
                next_ping = now + cadence;
            }

            // SRV-3: the window must be evaluated at the deadline, not only
            // when a probe happens to be due. Without this arm a peer that
            // went quiet just after a ping waits out a whole extra cadence,
            // which is up to 20 s in a lobby. The arm is idle while frames
            // arrive, because every frame moves `last_frame` forward.
            () = sleep_until(last_frame + rtt::LOST_AFTER) => {
                break End::Lost;
            }
        }
    };

    // SRV-3: the engine is told the transport is gone exactly once, whichever of
    // the exits above fired. The host owns the engine handle, so it also owns the
    // `Command::Connection { connected: false }`. `connection` is what keeps this
    // to *this* socket (SEC-9): another tab of the same account stays open.
    state.host.detach(player, connection).await;
    state.metrics.disconnect();
    tracing::debug!(
        player = ?player,
        end = ?end,
        "websocket connection closed"
    );
    close(&mut sink, end).await;
}

/// Writes one message, giving up when the connection has been marked slow
/// (SRV-7).
///
/// A socket write is the one place a stalled peer could block the engine, because
/// the write future does not observe the queue. Racing it against the slow signal
/// is what makes T-SRV-7's "the engine is never blocked" true even when the peer
/// stops reading mid-frame.
async fn write_message(sink: &mut Sink, message: Message, slow: &SlowSignal) -> bool {
    tokio::select! {
        result = sink.send(message) => result.is_ok(),
        () = slow.wait() => false,
    }
}

/// Sends one `Error` frame (PRO-8, PRO-10).
async fn send_error(sink: &mut Sink, slow: &SlowSignal, code: ErrorCode, message: &str) -> bool {
    match codec::encode_error(code, message) {
        Some(frame) => write_message(sink, Message::Binary(Bytes::from(frame)), slow).await,
        None => false,
    }
}

/// What [`handle_frame`] did with a client frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FrameOutcome {
    /// Handed the input to the lobby layer; a queued frame will answer it.
    Dispatched,
    /// Answered the frame directly, so no queued frame owes a turnaround.
    Answered,
}

/// Handles one binary frame from the client (PRO-2, PRO-10, SRV-6, SRV-12).
///
/// Returns `Err(end)` when the connection must stop, which is the case for a
/// frame the peer cannot recover from: a wrong protocol version (PRO-2) or a body
/// that is not a message (PRO-10). Recoverable answers — a rejected command, a
/// spent rate limit — are written to the socket and reported as `Ok`.
async fn handle_frame(
    state: &AppState,
    player: PlayerId,
    joins: &mut JoinLimiter,
    sink: &mut Sink,
    slow: &SlowSignal,
    rtt: &RttEwma,
    frame: &[u8],
) -> Result<FrameOutcome, End> {
    // SRV-4: the budget is charged against the clock at the moment the frame is
    // read, which is what the loop's own reading would be.
    let now = Instant::now();
    let envelope = match codec::decode(frame) {
        Ok(envelope) => envelope,
        Err(error) => {
            // PRO-2, PRO-10, PRO-8: the client is told which rule it broke, with
            // the code from the protocol crate rather than one invented here.
            let code = error.code();
            let message = error.to_string();
            let sent = send_error(sink, slow, code, &message).await;
            return Err(if sent { End::Fatal } else { End::Slow });
        }
    };

    // SRV-4: a join attempt is budgeted before it reaches the lobby layer, so an
    // address that has spent its five failures a minute is answered here and the
    // engine never sees the command. `allows` does not spend a token; only a
    // rejection below does, because SRV-4 limits *failed* attempts.
    let join_attempt = matches!(
        &envelope.msg,
        superminigames_protocol::ClientMessage::JoinLobby { .. }
    );
    if join_attempt && !joins.allows(&state.join_ips, now) {
        let sent = send_error(
            sink,
            slow,
            ErrorCode::RateLimited,
            "too many failed join attempts",
        )
        .await;
        return if sent {
            Ok(FrameOutcome::Answered)
        } else {
            Err(End::Slow)
        };
    }

    // LAT-6: the application-level `Ping` exists only for the client's own
    // latency display, so it is answered here and never reaches the engine.
    if let superminigames_protocol::ClientMessage::Ping { nonce } = envelope.msg {
        let pong = match codec::encode(&ServerMessage::Pong { nonce }) {
            Ok(frame) => frame,
            Err(error) => {
                tracing::error!(error = %error, "cannot encode a pong");
                return Ok(FrameOutcome::Answered);
            }
        };
        let written = write_message(sink, Message::Binary(Bytes::from(pong)), slow).await;
        return if written {
            Ok(FrameOutcome::Answered)
        } else {
            Err(End::Slow)
        };
    }

    // LAT-7, T-LAT-4: the credit is this process's own measurement. The client has
    // no field to put a value in — `deny_unknown_fields` rejects one — so nothing
    // it sends can raise the credit.
    let lag_credit_ms = rtt.lag_credit_ms();
    match state
        .host
        .dispatch(player, envelope.msg, lag_credit_ms)
        .await
    {
        Ok(()) => Ok(FrameOutcome::Dispatched),
        Err(error) => {
            // SRV-4: a rejected join is the one failure the budget counts. A
            // full lobby or a wrong phase is not a guess at a code, so it is
            // answered normally and costs nothing.
            if join_attempt && error.code() == ErrorCode::InvalidJoinCode {
                joins.record_failure(&state.join_ips, now);
            }
            // SRV-12 and the PLAN 3.5 table: one command, one answer. A full inbox
            // arrives here as `ServerBusy`.
            let code = error.code();
            let message = error.message().to_owned();
            let written = send_error(sink, slow, code, &message).await;
            if written {
                Ok(FrameOutcome::Answered)
            } else {
                Err(End::Slow)
            }
        }
    }
}

/// Sends the close frame for `end` and shuts the sink down (PRO-17).
async fn close(sink: &mut Sink, end: End) {
    let frame = CloseFrame {
        code: end.code(),
        reason: end.reason().into(),
    };
    // The peer may already be gone, so both steps ignore the outcome; the socket
    // is dropped either way.
    let _ = sink.send(Message::Close(Some(frame))).await;
    let _ = sink.close().await;
}
