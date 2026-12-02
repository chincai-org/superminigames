//! Outbound mail: the transport-agnostic sender (T3.8, SEC-19, SEC-20).
//!
//! [`EmailSender`] is deliberately object-safe without `#[async_trait]`: a
//! trait method that returns `impl Future` is not dyn-compatible, and
//! `AppState` holds an `Arc<dyn EmailSender>`, so the method returns a boxed
//! future instead. That is the one pattern in this crate for a trait object
//! that does asynchronous work.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use lettre::message::header::ContentType;
use lettre::message::{Mailbox, Message};
use lettre::transport::smtp::AsyncSmtpTransport;
use lettre::{AsyncTransport as _, Tokio1Executor};

use crate::config::Config;
use crate::error::ServerError;

/// One message the server wants to deliver (T3.8).
///
/// Every field is already validated: `to` is a lowercased address from the
/// accounts table (SEC-19), and the body is plain text (no HTML).
#[derive(Clone, Debug)]
pub struct OutboundMail {
    /// The recipient address (SEC-19).
    pub to: String,
    /// The subject line.
    pub subject: String,
    /// The plain-text body.
    pub body: String,
}

/// Why a delivery failed.
///
/// The variants carry the transport's own message and never the recipient's
/// address, so a log line made from this cannot leak an address (SEC-14).
#[derive(Debug, thiserror::Error)]
pub enum EmailError {
    /// The message could not be built from its fields.
    #[error("the mail message is malformed: {0}")]
    Message(String),
    /// The SMTP transport could not deliver the message.
    #[error("the mail transport failed: {0}")]
    Transport(String),
}

/// Deliver one message (T3.8).
///
/// The boxed-future return is what makes the trait object-safe, so `AppState`
/// can hold one sender regardless of the concrete transport.
pub trait EmailSender: Send + Sync {
    /// Send `message`, or report why it could not be sent.
    fn send(
        &self,
        message: OutboundMail,
    ) -> Pin<Box<dyn Future<Output = Result<(), EmailError>> + Send + '_>>;
}

/// The real SMTP sender, built from `SMG_EMAIL_DSN`/`SMG_EMAIL_FROM` (SEC-19).
pub struct SmtpSender {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
}

impl SmtpSender {
    /// Build the sender from the process configuration.
    ///
    /// `lettre` connects lazily per delivery, so this does not touch the
    /// network and cannot fail because the mail server is down; it fails only
    /// when the DSN or the sender address is malformed.
    pub fn from_config(config: &Config) -> Result<Arc<Self>, ServerError> {
        let transport = AsyncSmtpTransport::<Tokio1Executor>::from_url(&config.email_dsn)
            .map_err(|error| ServerError::EmailConfig(error.to_string()))?
            .build();
        let from = config
            .email_from
            .parse::<Mailbox>()
            .map_err(|error| ServerError::EmailConfig(error.to_string()))?;
        Ok(Arc::new(Self { transport, from }))
    }
}

impl EmailSender for SmtpSender {
    fn send(
        &self,
        message: OutboundMail,
    ) -> Pin<Box<dyn Future<Output = Result<(), EmailError>> + Send + '_>> {
        Box::pin(async move {
            let to = message
                .to
                .parse::<Mailbox>()
                .map_err(|error| EmailError::Message(error.to_string()))?;
            let email = Message::builder()
                .from(self.from.clone())
                .to(to)
                .subject(message.subject)
                .header(ContentType::TEXT_PLAIN)
                .body(message.body)
                .map_err(|error| EmailError::Message(error.to_string()))?;
            self.transport
                .send(email)
                .await
                .map(|_| ())
                .map_err(|error| EmailError::Transport(error.to_string()))
        })
    }
}

/// A sender that records every message instead of delivering it (T3.8 tests).
#[derive(Debug, Default)]
pub struct RecordingSender {
    messages: Mutex<Vec<OutboundMail>>,
}

impl RecordingSender {
    /// An empty recorder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Every message handed to this sender, oldest first.
    pub fn messages(&self) -> Vec<OutboundMail> {
        self.inner().clone()
    }

    /// Record `message` synchronously, so the lock is never held across an
    /// `await` and the returned future stays `Send`.
    fn record(&self, message: OutboundMail) {
        self.inner().push(message);
    }

    /// The recorded messages, with a poisoned lock treated as intact (FLR-8).
    fn inner(&self) -> std::sync::MutexGuard<'_, Vec<OutboundMail>> {
        self.messages
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl EmailSender for RecordingSender {
    fn send(
        &self,
        message: OutboundMail,
    ) -> Pin<Box<dyn Future<Output = Result<(), EmailError>> + Send + '_>> {
        self.record(message);
        Box::pin(async { Ok(()) })
    }
}
