//! A bounded, non-blocking outbound mail queue (T3.8, SEC-17, SEC-21).
//!
//! A request never waits for SMTP. It enqueues the message with `try_send`,
//! and a single background task drains the queue. The channel is bounded, so a
//! burst cannot grow memory without bound: when it is full the request answers
//! `server_busy` instead of blocking (SEC-17, SEC-20 "send mail asynchronously
//! so timing does not reveal it").

use std::sync::Arc;

use tokio::sync::mpsc;

use super::sender::{EmailSender, OutboundMail};

/// Queue depth: 256 outstanding messages (T3.8, SEC-17).
pub const MAIL_QUEUE_CAPACITY: usize = 256;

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
            // SEC-14: a delivery failure is logged without the address.
            if let Err(error) = email.send(message).await {
                tracing::warn!(error = %error, "outbound mail delivery failed");
            }
        }
    });
    MailQueue { sender }
}
