//! In-memory zeroizing secret wrapper and startup environment scrubbing.

use std::fmt;
use std::sync::atomic::{compiler_fence, Ordering};

pub const SECRET_ENV_VARS: &[&str] = &[
    "KIRI_PROVIDER_KEY",
    "ANTHROPIC_API_KEY",
    "KIRI_MODEL_KEY",
    "OPENAI_API_KEY",
];

#[derive(Clone, Default, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.trim().is_empty()
    }
}

impl From<String> for SecretString {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for SecretString {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl Drop for SecretString {
    fn drop(&mut self) {
        // SAFETY: setting all bytes to NUL produces valid UTF-8 and the Vec is cleared immediately.
        let bytes = unsafe { self.0.as_mut_vec() };
        for b in bytes.iter_mut() {
            unsafe { std::ptr::write_volatile(b, 0) };
        }
        compiler_fence(Ordering::SeqCst);
        bytes.clear();
    }
}

/// Remove provider/model secret environment variables from the engine process
/// immediately after reading them into `SecretString`.
pub fn scrub_env_secrets() {
    for name in SECRET_ENV_VARS {
        std::env::remove_var(name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_string_redacts_debug_and_display() {
        let s = SecretString::new("sk-ant-supersecret-12345");
        assert_eq!(format!("{s:?}"), "[REDACTED]");
        assert_eq!(format!("{s}"), "[REDACTED]");
        assert_eq!(s.expose(), "sk-ant-supersecret-12345");
    }
}
