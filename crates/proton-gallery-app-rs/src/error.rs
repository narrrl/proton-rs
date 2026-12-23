//! What can go wrong, and turning a Proton failure into it.

use proton_gallery_drive_rs::auth::{AuthError, cause_chain};
use proton_sdk::ProtonError;
use proton_sdk::api::ResponseCode;
use std::sync::Arc;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// A failure to show the user, or work that stopped on purpose. The text of
/// every variant is written for the user; the cause behind it is its
/// [`source`](std::error::Error::source).
#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    /// The request can't be carried out as things are: something is missing,
    /// not allowed, or not in a shape this app reads.
    #[error("{0}")]
    Message(String),
    /// A call to Proton failed. [`ProtonError::is_retriable`] on the source
    /// says whether trying again can help.
    #[error("{message}")]
    Remote {
        message: String,
        source: Arc<ProtonError>,
    },
    /// Proton did not answer in time.
    #[error("{0}")]
    Timeout(&'static str),
    /// The catalog, a file on this device, or a source other than Proton
    /// failed.
    #[error("{message}")]
    Local {
        message: String,
        source: Arc<dyn std::error::Error + Send + Sync>,
    },
    /// Proton no longer accepts the session. Only signing in again helps.
    #[error("Your Proton session expired. Sign in again to sync your library.")]
    SessionExpired,
    /// The work was cancelled, for example by signing out.
    #[error("cancelled")]
    Cancelled,
    /// The work belongs to an account that is no longer signed in.
    #[error("the account changed")]
    Stale,
}

impl Error {
    pub fn message(text: impl Into<String>) -> Self {
        Self::Message(text.into())
    }

    /// A failure on this device, described by its own text.
    pub(crate) fn local(source: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self::Local {
            message: source.to_string(),
            source: Arc::new(source),
        }
    }

    fn proton(message: String, source: ProtonError) -> Self {
        if session_revoked(&source) {
            Self::SessionExpired
        } else {
            Self::Remote {
                message,
                source: Arc::new(source),
            }
        }
    }
}

/// Log a failed Proton call and describe it with `message`, unless what
/// failed is the session itself: that is [`Error::SessionExpired`] wherever
/// it shows up.
pub fn remote(message: impl Into<String>) -> impl FnOnce(ProtonError) -> Error {
    let message = message.into();
    move |error| {
        tracing::warn!("{} ({})", message, cause_chain(&error));
        Error::proton(message, error)
    }
}

/// Whether Proton ended the session or the account, so that no request with
/// it can succeed again.
fn session_revoked(error: &ProtonError) -> bool {
    matches!(error, ProtonError::Api(api)
        if api.is_invalid_refresh_token()
            || matches!(api.code, ResponseCode::AccountDeleted | ResponseCode::AccountDisabled))
}

impl From<proton_gallery_rs::Error> for Error {
    fn from(error: proton_gallery_rs::Error) -> Self {
        let message = error.to_string();
        match error {
            proton_gallery_rs::Error::Cancelled => Self::Cancelled,
            proton_gallery_rs::Error::Remote {
                action,
                source: Some(source),
            } => match source.downcast::<ProtonError>() {
                Ok(source) => Self::proton(message, *source),
                Err(source) => Self::local(proton_gallery_rs::Error::Remote {
                    action,
                    source: Some(source),
                }),
            },
            other => Self::local(other),
        }
    }
}

impl From<AuthError> for Error {
    fn from(error: AuthError) -> Self {
        Self::Message(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proton_sdk::ProtonApiError;
    use std::error::Error as _;

    fn api(code: ResponseCode) -> ProtonError {
        ProtonError::Api(ProtonApiError {
            code,
            http_status: 422,
            message: "from the server".into(),
            details: None,
        })
    }

    #[test]
    fn a_revoked_session_is_reported_whatever_was_being_done() {
        for code in [
            ResponseCode::InvalidRefreshToken,
            ResponseCode::AccountDeleted,
            ResponseCode::AccountDisabled,
        ] {
            let error = remote("Couldn’t open My files.")(api(code));
            assert!(matches!(error, Error::SessionExpired), "{error:?}");
        }
    }

    #[test]
    fn a_failed_call_keeps_its_cause_and_shows_only_our_words() {
        let error = remote("Couldn’t open My files.")(api(ResponseCode::DoesNotExist));
        assert_eq!(error.to_string(), "Couldn’t open My files.");
        let Error::Remote { ref source, .. } = error else {
            panic!("{error:?}");
        };
        assert!(source.is_retriable());
        assert!(error.source().is_some());
    }

    #[test]
    fn a_revoked_session_is_seen_through_the_gallery_core() {
        let error = proton_gallery_rs::Error::remote(
            "could not list Proton Photos",
            api(ResponseCode::InvalidRefreshToken),
        );
        assert!(matches!(Error::from(error), Error::SessionExpired));
    }

    #[test]
    fn a_core_failure_keeps_its_text() {
        let core = proton_gallery_rs::Error::NotFound;
        let text = core.to_string();
        assert_eq!(Error::from(core).to_string(), text);
    }
}
