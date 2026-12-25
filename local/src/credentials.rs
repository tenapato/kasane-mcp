//! Opt-in OS storage. Never pass the key in argv or fall back to plaintext.
use anyhow::Result;
use sha2::{Digest, Sha256};

pub fn account(endpoint: &str, owner: &str, generation: &str, local: &str) -> String {
    let scope = serde_json::json!([endpoint, owner, generation, local]);
    Sha256::digest(scope.to_string())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

const SERVICE: &str = "org.kasane.local.sync";
#[cfg(target_os = "macos")]
pub mod native {
    use super::*;
    use security_framework::passwords;
    pub fn set(account: &str, key: &str) -> Result<()> {
        passwords::set_generic_password(SERVICE, account, key.as_bytes())?;
        Ok(())
    }
    pub fn get(account: &str) -> Result<String> {
        Ok(String::from_utf8(passwords::get_generic_password(
            SERVICE, account,
        )?)?)
    }
    pub fn remove(account: &str) -> Result<()> {
        passwords::delete_generic_password(SERVICE, account)?;
        Ok(())
    }
}

#[cfg(not(target_os = "macos"))]
pub mod native {
    use super::*;
    use anyhow::{Context, ensure};
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    fn run(account: &str, action: &str, key: Option<&str>) -> Result<Vec<u8>> {
        let mut c = Command::new("/usr/bin/secret-tool");
        c.env_remove("KASANE_MCP_TOKEN").arg(action);
        if key.is_some() {
            c.arg("--label=Kasane Local");
        }
        let mut child = c
            .args(["service", SERVICE, "account", account])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("Secret Service requires /usr/bin/secret-tool")?;
        if let Some(key) = key {
            child.stdin.take().unwrap().write_all(key.as_bytes())?;
        }
        let out = child.wait_with_output()?;
        ensure!(out.status.success(), "Secret Service operation failed");
        Ok(out.stdout)
    }
    pub fn set(account: &str, key: &str) -> Result<()> {
        run(account, "store", Some(key))?;
        Ok(())
    }
    pub fn get(account: &str) -> Result<String> {
        Ok(String::from_utf8(run(account, "lookup", None)?)?
            .trim_end()
            .into())
    }
    pub fn remove(account: &str) -> Result<()> {
        run(account, "clear", None)?;
        Ok(())
    }
}

#[test]
fn credential_scope_isolated() {
    let a = account("endpoint", "alice", "generation", "local");
    for other in [
        account("other", "alice", "generation", "local"),
        account("endpoint", "bob", "generation", "local"),
        account("endpoint", "alice", "other", "local"),
        account("endpoint", "alice", "generation", "other"),
    ] {
        assert_ne!(a, other)
    }
}
