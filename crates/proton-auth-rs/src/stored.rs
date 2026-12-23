use std::collections::BTreeMap;

use proton_sdk::account::KeyPassphrases;
use proton_sdk::session::{PasswordMode, ResumeParameters};
use serde::{Deserialize, Serialize};
use zeroize::Zeroize as _;

/// [`ResumeParameters`] as the apps store them.
///
/// The field names and Proton's numbers for the password mode are the ones
/// every app of the family already writes, so existing sessions still read. An
/// app that stores more beside it embeds this with `#[serde(flatten)]`.
///
/// Create it from the parameters of a sign-in, and again from
/// `ProtonApiSession::resume_parameters_with` whenever the tokens are renewed.
/// The tokens are cleared from memory on drop.
#[derive(Clone, Serialize, Deserialize)]
pub struct StoredSession {
    pub session_id: String,
    pub username: String,
    pub user_id: String,
    pub access_token: String,
    pub refresh_token: String,
    pub scopes: Vec<String>,
    /// `1` for a single password, `2` for a separate mailbox password.
    pub password_mode: u8,
}

impl From<ResumeParameters> for StoredSession {
    fn from(params: ResumeParameters) -> Self {
        Self {
            session_id: params.session_id.as_str().to_owned(),
            username: params.username,
            user_id: params.user_id.as_str().to_owned(),
            access_token: params.access_token,
            refresh_token: params.refresh_token,
            scopes: params.scopes,
            // Proton's numbers are 1 and 2.
            password_mode: params.password_mode.to_wire() as u8,
        }
    }
}

impl StoredSession {
    /// What `ProtonApiSession::resume` needs.
    pub fn resume_parameters(&self) -> ResumeParameters {
        ResumeParameters {
            session_id: self.session_id.clone().into(),
            username: self.username.clone(),
            user_id: self.user_id.clone().into(),
            access_token: self.access_token.clone(),
            refresh_token: self.refresh_token.clone(),
            scopes: self.scopes.clone(),
            is_waiting_for_second_factor_code: false,
            password_mode: PasswordMode::from_wire(self.password_mode.into()),
        }
    }
}

impl Drop for StoredSession {
    fn drop(&mut self) {
        self.access_token.zeroize();
        self.refresh_token.zeroize();
    }
}

impl std::fmt::Debug for StoredSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredSession").finish_non_exhaustive()
    }
}

/// [`KeyPassphrases`] as the apps store them: key ID to passphrase, as text.
///
/// Passphrases are bcrypt output and therefore ASCII. They are cleared from
/// memory on drop.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StoredPassphrases(BTreeMap<String, String>);

impl StoredPassphrases {
    /// Without any passphrase nothing can be decrypted: ask for a sign-in.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<&KeyPassphrases> for StoredPassphrases {
    fn from(passphrases: &KeyPassphrases) -> Self {
        Self(
            passphrases
                .iter()
                .filter_map(|(id, passphrase)| {
                    Some((
                        id.to_owned(),
                        std::str::from_utf8(passphrase).ok()?.to_owned(),
                    ))
                })
                .collect(),
        )
    }
}

impl From<&StoredPassphrases> for KeyPassphrases {
    fn from(stored: &StoredPassphrases) -> Self {
        stored
            .0
            .iter()
            .map(|(id, passphrase)| (id.as_str(), passphrase.as_bytes()))
            .collect()
    }
}

impl Drop for StoredPassphrases {
    fn drop(&mut self) {
        self.0.values_mut().for_each(|value| value.zeroize());
    }
}

impl std::fmt::Debug for StoredPassphrases {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "StoredPassphrases({} keys)", self.0.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAVED: &str = r#"{"session_id":"sid","username":"user","user_id":"uid","access_token":"access","refresh_token":"refresh","scopes":["full"],"password_mode":1}"#;

    #[test]
    fn the_layout_of_existing_sessions_is_kept() {
        let stored: StoredSession = serde_json::from_str(SAVED).unwrap();
        let params = stored.resume_parameters();
        assert_eq!(params.session_id.as_str(), "sid");
        assert_eq!(params.user_id.as_str(), "uid");
        assert_eq!(params.access_token, "access");
        assert_eq!(params.password_mode, PasswordMode::Single);
        assert!(!params.is_waiting_for_second_factor_code);
        let again = serde_json::to_string(&StoredSession::from(params)).unwrap();
        assert_eq!(again, SAVED);
        assert!(!format!("{stored:?}").contains("access"));
    }

    #[test]
    fn an_app_stores_its_own_fields_beside_it() {
        #[derive(Serialize, Deserialize)]
        struct Saved {
            #[serde(flatten)]
            session: StoredSession,
            key_passphrases: StoredPassphrases,
        }
        let text = format!(
            r#"{},"key_passphrases":{{"key":"pass"}}}}"#,
            SAVED.strip_suffix('}').unwrap()
        );
        let saved: Saved = serde_json::from_str(&text).unwrap();
        assert_eq!(saved.session.username, "user");
        assert_eq!(serde_json::to_string(&saved).unwrap(), text);
        let keys = KeyPassphrases::from(&saved.key_passphrases);
        assert_eq!(keys.iter().next(), Some(("key", b"pass".as_slice())));
        assert!(!format!("{:?}", saved.key_passphrases).contains("pass\""));
        assert!(StoredPassphrases::default().is_empty());
    }
}
