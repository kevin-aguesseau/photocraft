//! The OpenAI API key, kept in the macOS Keychain.
//!
//! PhotoCraft talks to the Keychain through Apple's own `/usr/bin/security` tool rather than FFI
//! (no `unsafe`, no new dependency). Saving runs `security -i` and writes the command on its **stdin**, so the key
//! never appears in a process's arguments. `OPENAI_API_KEY`, when set, takes precedence (for
//! development) and is never written anywhere.

use std::io::Write;
use std::process::{Command, Stdio};

/// Keychain service and account of the key.
pub const SERVICE: &str = "ai.storyteller.photocraft.openai";
pub const ACCOUNT: &str = "api-key";

/// Where the key lives.
pub trait SecretStore: Send {
    fn get(&self) -> Result<Option<String>, String>;
    fn set(&self, key: &str) -> Result<(), String>;
    fn delete(&self) -> Result<(), String>;
}

/// Is `key` shaped like an API key? (Letters, digits, `-` and `_` only, 20–512 characters; this
/// also keeps it safe to put on the `security -i` command line.)
pub fn valid_key(key: &str) -> bool {
    (20..=512).contains(&key.len()) && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Whether this computer has a key store the panel can save to.
pub const SUPPORTED: bool = cfg!(target_os = "macos");

/// The login keychain, through `/usr/bin/security`.
pub struct Keychain {
    pub service: String,
    pub account: String,
}

impl Default for Keychain {
    fn default() -> Self {
        Keychain { service: SERVICE.into(), account: ACCOUNT.into() }
    }
}

const SECURITY: &str = "/usr/bin/security";

impl Keychain {
    /// Run `security -i` with `line` on stdin (one command, then end of input).
    fn interactive(&self, line: &str) -> Result<std::process::Output, String> {
        let mut child = Command::new(SECURITY)
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("couldn't open the Keychain: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(line.as_bytes()).map_err(|e| format!("couldn't talk to the Keychain: {e}"))?;
        }
        child.wait_with_output().map_err(|e| format!("couldn't talk to the Keychain: {e}"))
    }
}

fn plain(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

impl SecretStore for Keychain {
    fn get(&self) -> Result<Option<String>, String> {
        if !SUPPORTED {
            return Ok(None);
        }
        let out = Command::new(SECURITY)
            .args(["find-generic-password", "-s", &self.service, "-a", &self.account, "-w"])
            .stderr(Stdio::null())
            .output()
            .map_err(|e| format!("couldn't open the Keychain: {e}"))?;
        if !out.status.success() {
            // 44: not found
            return Ok(None);
        }
        let key = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok((!key.is_empty()).then_some(key))
    }

    fn set(&self, key: &str) -> Result<(), String> {
        if !valid_key(key) {
            return Err("That doesn't look like an API key (letters, digits, - and _ only).".into());
        }
        if !SUPPORTED {
            return Err("Saving a key needs the macOS Keychain. Set OPENAI_API_KEY instead.".into());
        }
        if !plain(&self.service) || !plain(&self.account) {
            return Err("bad Keychain item name".into());
        }
        // -U updates an existing item
        let out = self.interactive(&format!("add-generic-password -U -s {} -a {} -l PhotoCraft -w {key}\n", self.service, self.account))?;
        let err = String::from_utf8_lossy(&out.stderr).replace(key, "***");
        if !out.status.success() || err.to_lowercase().contains("error") {
            return Err(format!("the Keychain refused to save the key: {}", err.trim()));
        }
        Ok(())
    }

    fn delete(&self) -> Result<(), String> {
        if !SUPPORTED {
            return Ok(());
        }
        // The exit status says whether there was one; either way it is gone now.
        Command::new(SECURITY)
            .args(["delete-generic-password", "-s", &self.service, "-a", &self.account])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("couldn't open the Keychain: {e}"))?;
        Ok(())
    }
}

/// The key to use: `OPENAI_API_KEY` first, then the store.
pub fn api_key(store: &dyn SecretStore) -> Result<Option<String>, String> {
    if let Ok(k) = std::env::var("OPENAI_API_KEY")
        && !k.trim().is_empty()
    {
        return Ok(Some(k.trim().to_string()));
    }
    store.get()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_key_shaped_strings_are_accepted() {
        assert!(valid_key("sk-proj-abcdefghijklmnopqrstuvwxyz_0123456789"));
        for bad in ["", "short", "sk-abc def ghi jkl mno pqr", "sk-abcdefghijklmnopqrstu\n-w x", "sk-abcdefghijklmnopqrst;rm", &"a".repeat(600)] {
            assert!(!valid_key(bad), "{bad:?}");
        }
    }

    /// Writes a throwaway item to the login keychain; run with PHOTOCRAFT_TEST_KEYCHAIN=1.
    #[test]
    fn round_trip_through_the_real_keychain() {
        if std::env::var("PHOTOCRAFT_TEST_KEYCHAIN").as_deref() != Ok("1") || !cfg!(target_os = "macos") {
            return;
        }
        let k = Keychain { service: "ai.storyteller.photocraft.test".into(), account: format!("t{}", std::process::id()) };
        let key = "sk-test-abcdefghijklmnopqrstuvwxyz";
        k.set(key).unwrap();
        assert_eq!(k.get().unwrap().as_deref(), Some(key));
        k.set("sk-test-zyxwvutsrqponmlkjihgfedcba").unwrap();
        assert_eq!(k.get().unwrap().as_deref(), Some("sk-test-zyxwvutsrqponmlkjihgfedcba"));
        k.delete().unwrap();
        assert_eq!(k.get().unwrap(), None);
    }
}
