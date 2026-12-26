//! App passwords live in the desktop wallet, never in the database or logs.
pub enum Lookup {
    Found(String),
    /// The wallet answered and has no entry for this account.
    Missing,
    /// The wallet is locked or not running yet. Worth retrying, never worth a sign-in prompt.
    NotReady,
}

#[cfg(not(feature = "testing"))]
mod imp {
    use super::Lookup;
    use secret_service::{blocking::SecretService, EncryptionType, Error};
    use std::collections::HashMap;

    fn attrs(email: &str) -> HashMap<&str, &str> {
        HashMap::from([("application", "lorikeet"), ("account", email)])
    }

    pub fn get(email: &str) -> Lookup {
        let read = || -> Result<Option<Vec<u8>>, Error> {
            let ss = SecretService::connect(EncryptionType::Dh)?;
            let c = ss.get_default_collection()?;
            // Checked first so a locked wallet never makes an unlock dialog appear.
            if c.is_locked()? {
                return Err(Error::Locked);
            }
            match c.search_items(attrs(email))?.first() {
                Some(i) => Ok(Some(i.get_secret()?)),
                None => Ok(None),
            }
        };
        match read() {
            Ok(Some(b)) => Lookup::Found(String::from_utf8_lossy(&b).into_owned()),
            Ok(None) => Lookup::Missing,
            Err(_) => Lookup::NotReady,
        }
    }

    pub fn set(email: &str, password: &str) -> Result<(), String> {
        let go = || -> Result<(), Error> {
            let ss = SecretService::connect(EncryptionType::Dh)?;
            let c = ss.get_default_collection()?;
            // The user is signing in right now, so an unlock prompt is expected here.
            c.ensure_unlocked().or_else(|_| c.unlock())?;
            c.create_item(&format!("Lorikeet ({email})"), attrs(email), password.as_bytes(), true, "text/plain")?;
            Ok(())
        };
        go().map_err(|e| e.to_string())
    }

    pub fn delete(email: &str) -> Result<(), String> {
        let go = || -> Result<(), Error> {
            let ss = SecretService::connect(EncryptionType::Dh)?;
            let c = ss.get_default_collection()?;
            for i in c.search_items(attrs(email))? {
                i.delete()?;
            }
            Ok(())
        };
        go().map_err(|e| e.to_string())
    }
}

#[cfg(feature = "testing")]
mod imp {
    use super::Lookup;
    use std::path::PathBuf;

    fn path(email: &str) -> PathBuf {
        crate::data_dir().join(format!("test-secret-{email}"))
    }
    pub fn get(email: &str) -> Lookup {
        if crate::data_dir().join("wallet-locked").exists() {
            return Lookup::NotReady;
        }
        std::fs::read_to_string(path(email)).map(Lookup::Found).unwrap_or(Lookup::Missing)
    }
    pub fn set(email: &str, password: &str) -> Result<(), String> {
        std::fs::write(path(email), password).map_err(|e| e.to_string())
    }
    pub fn delete(email: &str) -> Result<(), String> {
        std::fs::remove_file(path(email)).map_err(|e| e.to_string())
    }
}

pub use imp::*;
