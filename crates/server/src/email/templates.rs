//! Plain-text bodies for the account emails (T3.8, SEC-19, SEC-20).
//!
//! Every mail is a subject plus a plain-text body: no HTML, so there is nothing
//! to escape and no tracking pixels to leak a reader (SEC-14). The token only
//! ever appears in the body link, never in a subject that a mail server might
//! log.

use super::sender::OutboundMail;

/// The subject every verification mail carries.
const VERIFY_SUBJECT: &str = "Confirm your SuperMiniGames email address";
/// The subject every reset mail carries.
const RESET_SUBJECT: &str = "Reset your SuperMiniGames password";
/// The subject of the "your password changed" notice (SEC-20, SEC-22).
const PASSWORD_CHANGED_SUBJECT: &str = "Your SuperMiniGames password was changed";

/// The confirmation link for `token` against `base_url` (SEC-19).
///
/// The target is a **client page**, not the API: `POST /api/v1/email/verify` is
/// the only way to spend a token (PLAN 3.2) and it takes a JSON body, so a
/// browser following this link could never complete the request. The page at
/// `/verify` reads `token` from the query string and POSTs it. `base_url` is
/// therefore the client origin (`SMG_PUBLIC_BASE_URL`), and the two route names
/// are the contract with the UI milestone.
fn verify_link(base_url: &str, token: &str) -> String {
    format!("{}/verify?token={token}", base_url.trim_end_matches('/'))
}

/// The reset link for `token` against `base_url` (SEC-20); see [`verify_link`]
/// for why this is a client page rather than `/api/v1/password/reset`.
fn reset_link(base_url: &str, token: &str) -> String {
    format!("{}/reset?token={token}", base_url.trim_end_matches('/'))
}

/// The registration confirmation mail (SEC-19).
pub fn verify(to: &str, base_url: &str, token: &str) -> OutboundMail {
    OutboundMail {
        to: to.to_owned(),
        subject: VERIFY_SUBJECT.to_owned(),
        body: format!(
            "Welcome to SuperMiniGames.\r\n\r\n\
             Open this link within 24 hours to confirm your email address:\r\n\
             {}\r\n\r\n\
             If you did not create an account, ignore this message.\r\n",
            verify_link(base_url, token)
        ),
    }
}

/// The "already registered" notice (SEC-19).
///
/// No token: the address already belongs to an active account, so there is
/// nothing to confirm.
pub fn already_registered(to: &str) -> OutboundMail {
    OutboundMail {
        to: to.to_owned(),
        subject: String::from("SuperMiniGames registration attempt"),
        body: String::from(
            "Someone tried to register a SuperMiniGames account with this email \
             address, which already belongs to an active account.\r\n\r\n\
             If that was you, sign in instead, or reset your password from the \
             sign-in page. If not, you can ignore this message.\r\n",
        ),
    }
}

/// The password-reset mail (SEC-20).
pub fn reset(to: &str, base_url: &str, token: &str) -> OutboundMail {
    OutboundMail {
        to: to.to_owned(),
        subject: RESET_SUBJECT.to_owned(),
        body: format!(
            "Open this link within 30 minutes to choose a new password:\r\n\
             {}\r\n\r\n\
             The link works once. If you did not ask to reset your password, \
             ignore this message; your password has not changed.\r\n",
            reset_link(base_url, token)
        ),
    }
}

/// The "your password was changed" notice (SEC-20, SEC-22).
pub fn password_changed(to: &str) -> OutboundMail {
    OutboundMail {
        to: to.to_owned(),
        subject: PASSWORD_CHANGED_SUBJECT.to_owned(),
        body: String::from(
            "The password for your SuperMiniGames account was changed, and \
             every signed-in session was signed out.\r\n\r\n\
             If you did not do this, reset your password immediately.\r\n",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{reset_link, verify_link};

    /// An emailed link is a page a browser can open and a form can submit,
    /// never the JSON API endpoint itself. SPEC section 17 has no test ID for
    /// the link shape, so this carries none.
    // TEST: none (the mail link target; SEC-19/SEC-20 describe the flow)
    // REQ: SEC-19, SEC-20
    #[test]
    fn an_emailed_link_points_at_a_page_not_the_api() {
        let verify = verify_link("https://localhost:8443/", "abc123");
        assert_eq!(verify, "https://localhost:8443/verify?token=abc123");
        assert!(
            !verify.contains("/api/v1/"),
            "a GET on the API path could never spend the token: {verify}"
        );
        assert_eq!(
            reset_link("https://localhost:8443", "abc123"),
            "https://localhost:8443/reset?token=abc123"
        );
    }
}
