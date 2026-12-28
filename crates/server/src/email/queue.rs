//! A bounded, non-blocking outbound mail queue (T3.8, SEC-17, SEC-21).
//!
//! A request never waits for SMTP. It enqueues the message with `try_send`,
//! and a single background task drains the queue. The channel is bounded, so a
//! burst cannot grow memory without bound: when it is full the request answers
//! `server_busy` instead of blocking (SEC-17, SEC-20 "send mail asynchronously
//! so timing does not reveal it").

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;

use super::sender::{EmailError, EmailSender, OutboundMail};

/// Queue depth: 256 outstanding messages (T3.8, SEC-17).
pub const MAIL_QUEUE_CAPACITY: usize = 256;

/// Longest one delivery may occupy the single worker task (SEC-17).
///
/// SMTP can hang on a dead peer; without a bound one stuck connection would
/// block every later message and let the queue fill until requests see
/// `server_busy`.
const SEND_TIMEOUT: Duration = Duration::from_secs(30);

/// The enqueue side of the mail queue (T3.8).
#[derive(Clone, Debug)]
pub struct MailQueue {
    sender: mpsc::Sender<OutboundMail>,
}

impl MailQueue {
    /// Enqueue `message` without waiting.
    ///
    /// Returns `false` when the queue is full, which the caller maps to
    /// `server_busy` (SEC-17).
    pub fn try_send(&self, message: OutboundMail) -> bool {
        self.sender.try_send(message).is_ok()
    }
}

/// Start the one background delivery task and return the enqueue side.
///
/// The task ends when every `MailQueue` clone is dropped, so it does not
/// outlive the process's state.
pub fn spawn(email: Arc<dyn EmailSender>) -> MailQueue {
    let (sender, mut receiver) = mpsc::channel::<OutboundMail>(MAIL_QUEUE_CAPACITY);
    tokio::spawn(async move {
        while let Some(message) = receiver.recv().await {
            // SEC-14: an SMTP transport response can echo the recipient, so
            // only the failure kind is logged. The timeout keeps one dead peer
            // from wedging the worker for every later message (SEC-17).
            match tokio::time::timeout(SEND_TIMEOUT, email.send(message)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    let kind = match error {
                        EmailError::Message(_) => "message",
                        EmailError::Transport => "transport",
                    };
                    tracing::warn!(kind, "outbound mail delivery failed");
                }
                Err(_) => {
                    tracing::warn!(
                        timeout_secs = SEND_TIMEOUT.as_secs(),
                        "outbound mail timed out"
                    );
                }
            }
        }
    });
    MailQueue { sender }
}
