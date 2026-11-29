//! The GitHub App private key, stored encrypted for the current Windows
//! user with DPAPI (`CryptProtectData`). Windows Credential Manager limits
//! secrets to 2560 bytes, which is too small for a PEM key.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::config::{GithubConfig, data_dir};

pub fn default_key_path() -> PathBuf {
    data_dir().join("app-key.dpapi")
}

/// Checks that the text looks like a PEM private key.
pub fn validate_pem(pem: &[u8]) -> Result<()> {
    let text = std::str::from_utf8(pem).context("key file is not text")?;
    if !text.contains("PRIVATE KEY-----") {
        bail!("key file has no PEM private key");
    }
    jsonwebtoken::EncodingKey::from_rsa_pem(pem).context("key is not an RSA private key")?;
    Ok(())
}

/// Encrypts and writes the key.
pub fn store(pem: &[u8], path: &Path) -> Result<()> {
    validate_pem(pem)?;
    let sealed = protect(pem)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, sealed).with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

pub fn load(path: &Path) -> Result<Vec<u8>> {
    let sealed = std::fs::read(path).with_context(|| {
        format!(
            "no stored GitHub App key at {} (run `runnerdeck key import <file.pem>`)",
            path.display()
        )
    })?;
    unprotect(&sealed)
}

pub fn remove(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// The key for this config: `private_key_path` if set, else the stored key.
pub fn resolve(cfg: &GithubConfig) -> Result<Vec<u8>> {
    match &cfg.private_key_path {
        Some(p) => std::fs::read(p).with_context(|| format!("read key {}", p.display())),
        None => load(&default_key_path()),
    }
}

#[cfg(windows)]
fn protect(data: &[u8]) -> Result<Vec<u8>> {
    dpapi::protect(data)
}

#[cfg(windows)]
fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
    dpapi::unprotect(data)
}

#[cfg(not(windows))]
fn protect(_data: &[u8]) -> Result<Vec<u8>> {
    bail!("stored keys need Windows; set github.private_key_path instead")
}

#[cfg(not(windows))]
fn unprotect(_data: &[u8]) -> Result<Vec<u8>> {
    bail!("stored keys need Windows; set github.private_key_path instead")
}

#[cfg(windows)]
mod dpapi {
    use anyhow::{Context, Result};
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    use windows::core::PCWSTR;

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        }
    }

    unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        // SAFETY: Windows allocated `cbData` bytes at `pbData` with LocalAlloc.
        let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
        unsafe {
            let _ = LocalFree(Some(HLOCAL(out.pbData as _)));
        }
        v
    }

    pub fn protect(data: &[u8]) -> Result<Vec<u8>> {
        let input = blob(data);
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptProtectData(
                &input,
                PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
            .context("encrypt key with DPAPI")?;
            Ok(take(out))
        }
    }

    pub fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
        let input = blob(data);
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptUnprotectData(
                &input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
            .context("decrypt stored key (was it stored by another Windows user?)")?;
            Ok(take(out))
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    const KEY: &str = include_str!("../tests/data/test-key.pem");

    #[test]
    fn store_load_remove() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k.dpapi");
        store(KEY.as_bytes(), &path).unwrap();
        let raw = std::fs::read(&path).unwrap();
        assert!(
            !raw.windows(10).any(|w| w == b"PRIVATE KE"),
            "stored in clear"
        );
        assert_eq!(load(&path).unwrap(), KEY.as_bytes());
        remove(&path).unwrap();
        remove(&path).unwrap();
        assert!(load(&path).is_err());
    }

    #[test]
    fn rejects_non_keys() {
        let dir = tempfile::tempdir().unwrap();
        assert!(store(b"hello", &dir.path().join("k")).is_err());
    }
}
