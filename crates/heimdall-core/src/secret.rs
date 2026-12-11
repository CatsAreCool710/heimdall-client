//! Text that must never show in a log: passwords, login tokens and links,
//! second-factor codes, recovery words.
//!
//! [`Hidden`] keeps it in the secrecy crate's `SecretString`: its `Debug`
//! prints `[REDACTED]`, so a stray `?password` in a log line gives nothing
//! away, and the memory is wiped when it is dropped. Reading it takes an
//! explicit [`Hidden::expose`], which is easy to find in review.

use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A secret as text. See the module's notes.
#[derive(Clone)]
pub struct Hidden(SecretString);

impl Hidden {
    pub fn new(text: impl Into<String>) -> Hidden {
        Hidden(SecretString::from(text.into()))
    }

    /// The secret itself: for using it, never for showing or logging it.
    pub fn expose(&self) -> &str {
        self.0.expose_secret()
    }

    pub fn is_empty(&self) -> bool {
        self.expose().is_empty()
    }
}

impl Default for Hidden {
    fn default() -> Self {
        Hidden::new(String::new())
    }
}

impl std::fmt::Debug for Hidden {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl PartialEq for Hidden {
    fn eq(&self, other: &Self) -> bool {
        self.expose() == other.expose()
    }
}

impl Eq for Hidden {}

impl PartialEq<str> for Hidden {
    fn eq(&self, other: &str) -> bool {
        self.expose() == other
    }
}

impl PartialEq<&str> for Hidden {
    fn eq(&self, other: &&str) -> bool {
        self.expose() == *other
    }
}

impl From<String> for Hidden {
    fn from(text: String) -> Self {
        Hidden::new(text)
    }
}

impl From<&str> for Hidden {
    fn from(text: &str) -> Self {
        Hidden::new(text)
    }
}

/// As plain text: commands cross the control socket, which only this
/// user's programs can open, and which carries what they type.
impl Serialize for Hidden {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.expose())
    }
}

impl<'de> Deserialize<'de> for Hidden {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Hidden::new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_shows_it() {
        let secret = Hidden::from("correct horse");
        assert_eq!(format!("{secret:?}"), "[REDACTED]");
        assert_eq!(format!("{:?}", Some(&secret)), "Some([REDACTED])");
        assert_eq!(secret.expose(), "correct horse");
        assert_eq!(secret, Hidden::new("correct horse"));
        assert!(Hidden::default().is_empty());
        // It still crosses the control socket as what it is.
        let json = serde_json::to_string(&secret).unwrap();
        assert_eq!(json, "\"correct horse\"");
        assert_eq!(serde_json::from_str::<Hidden>(&json).unwrap(), secret);
    }
}
