use std::{collections::HashMap, sync::Mutex};
use thiserror::Error;

#[derive(Debug, Error)]
#[error("credential store operation failed")]
pub struct SecretError;

pub trait SecretStore: Send + Sync {
    fn set(&self, id: &str, value: &str) -> Result<(), SecretError>;
    fn get(&self, id: &str) -> Result<Option<String>, SecretError>;
    fn delete(&self, id: &str) -> Result<(), SecretError>;
}

#[derive(Default)]
pub struct MemorySecretStore(Mutex<HashMap<String, String>>);

impl SecretStore for MemorySecretStore {
    fn set(&self, id: &str, value: &str) -> Result<(), SecretError> {
        self.0
            .lock()
            .map_err(|_| SecretError)?
            .insert(id.into(), value.into());
        Ok(())
    }
    fn get(&self, id: &str) -> Result<Option<String>, SecretError> {
        Ok(self.0.lock().map_err(|_| SecretError)?.get(id).cloned())
    }
    fn delete(&self, id: &str) -> Result<(), SecretError> {
        self.0.lock().map_err(|_| SecretError)?.remove(id);
        Ok(())
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[derive(Default)]
pub struct OsSecretStore;

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
impl SecretStore for OsSecretStore {
    fn set(&self, id: &str, value: &str) -> Result<(), SecretError> {
        keyring::Entry::new("Hinomo Studio", id)
            .and_then(|entry| entry.set_password(value))
            .map_err(|_| SecretError)
    }
    fn get(&self, id: &str) -> Result<Option<String>, SecretError> {
        match keyring::Entry::new("Hinomo Studio", id).and_then(|entry| entry.get_password()) {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(SecretError),
        }
    }
    fn delete(&self, id: &str) -> Result<(), SecretError> {
        match keyring::Entry::new("Hinomo Studio", id).and_then(|entry| entry.delete_credential()) {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(SecretError),
        }
    }
}
