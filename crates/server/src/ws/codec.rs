//! The gateway's frame codec (PRO-1, PRO-2, PRO-3, PRO-10, SRV-6, T3.4).
//!
//! One WebSocket binary frame carries exactly one [`Envelope`] (PLAN 3.3). The
//! gateway does not parse MessagePack itself: every frame goes through the
//! protocol crate's `decode_client`, which bounds the frame, checks `v` and only
//! then parses the body (PRO-2, PRO-10, SEC-10). A second implementation here
//! would be a second place to get that order wrong.
//!
//! The size knobs in this module are the ones the upgrade handler installs on the
//! socket. They are `pub` so a reviewer can read the real numbers instead of the
//! defaults, and so the tests assert them (PERF-6, PRO-10, SRV-7).

use superminigames_protocol::envelope::{
    ClientEnvelope, Envelope, ProtocolError, decode_client, encode_server,
};
use superminigames_protocol::error_code::ErrorCode;
use superminigames_protocol::server_msg::ServerMessage;
use superminigames_protocol::version::MAX_MESSAGE_BYTES;

/// The WebSocket subprotocol the gateway offers and requires (PLAN 3.3).
///
/// A browser can set `Sec-WebSocket-Protocol` on a `WebSocket`, but not an
/// `Origin`-independent header, so this is the one place a page can state which
/// protocol version it speaks; the envelope's `v` is still authoritative (PRO-2).
pub const SUBPROTOCOL: &str = "smg.v1";

/// The largest frame the gateway reads or writes (PRO-10).
pub const MAX_FRAME_BYTES: usize = MAX_MESSAGE_BYTES;

/// The read buffer a connection starts with (PERF-6).
///
/// PERF-6 bounds the per-connection read buffer at "starts at ≤ 4 KiB and never
/// exceeds 64 KiB"; [`MAX_MESSAGE_BYTES`] is the second half of that bound
/// (PRO-10). `tungstenite` treats this as an allocation hint, so a smaller value
/// only lowers idle memory — it never truncates a message.
pub const READ_BUFFER_BYTES: usize = 4 * 1024;

/// The socket write buffer, above which the transport starts to buffer
/// (SRV-7).
///
/// LAT-1 forbids batching and delaying on the tick path, so the buffer is small
/// and every send is followed by the reader's own turn; a value of `0` would
/// force one syscall per frame instead.
pub const WRITE_BUFFER_BYTES: usize = 4 * 1024;

/// The hard cap on bytes buffered for one slow client (SRV-7, PERF-6).
///
/// Above this `tungstenite` stops accepting a write instead of growing the
/// buffer, which is what turns a stalled peer into a write error rather than
/// unbounded memory. It must stay greater than [`WRITE_BUFFER_BYTES`].
pub const MAX_WRITE_BUFFER_BYTES: usize = 64 * 1024;

/// Decodes one binary frame (PRO-2, PRO-10, SRV-6).
///
/// # Errors
/// [`ProtocolError`], whose [`ProtocolError::code`] is the code the client is
/// told about: `protocol_mismatch` for a wrong `v` and `malformed_message` for a
/// frame that is too large or not a valid message.
pub fn decode(frame: &[u8]) -> Result<ClientEnvelope, ProtocolError> {
    decode_client(frame)
}

/// Encodes one server message for one recipient (PRO-1, PRO-3, LAT-3).
///
/// Serialization happens on the connection task that owns the recipient, so the
/// engine's tick path never serializes (LAT-3). Two connections therefore encode
/// their own copy; only shared, already-encoded state would justify sharing
/// `Bytes`, and the gateway has none of it before the message is encoded.
///
/// # Errors
/// [`ProtocolError::Unencodable`], which is a defect in this crate rather than
/// peer input.
pub fn encode(message: &ServerMessage) -> Result<Vec<u8>, ProtocolError> {
    encode_server(&Envelope::new(message.clone()))
}

/// The `Error` frame the gateway sends before it closes (PRO-2, PRO-8, PRO-10).
pub fn error(code: ErrorCode, message: impl Into<String>) -> ServerMessage {
    ServerMessage::Error {
        code,
        message: message.into(),
    }
}

/// Encodes an error frame, ignoring an encoder defect (FLR-8).
///
/// The gateway is already tearing the connection down when it calls this, so a
/// failure here has nowhere left to go; the log line keeps the detail and the
/// socket is closed either way.
pub fn encode_error(code: ErrorCode, message: impl Into<String>) -> Option<Vec<u8>> {
    match encode(&error(code, message)) {
        Ok(frame) => Some(frame),
        Err(error) => {
            tracing::error!(error = %error, "cannot encode an error frame");
            None
        }
    }
}
