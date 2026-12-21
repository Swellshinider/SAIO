//! Per-project secret storage backed by OS-level encryption.
//!
//! Only non-secret `SecretMeta` records live in SQLite (`.saio/saio.db`). Secret values live
//! encrypted under `<project>/.saio/secrets/<id>.bin` (Windows DPAPI) or in the OS keyring
//! (`security` on macOS, `secret-tool` on Linux). Secret names and ids are never copied by
//! project `copy-from`, and values are never written to logs, workflow JSON, or diffs.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use crate::error::{Error, Result};
use crate::model::SecretMeta;
use crate::store::Store;

#[cfg(target_os = "windows")]
pub const SECRETS_DIR: &str = "secrets";
pub const SECRET_META_KIND: &str = "secret_meta";

/// Abstraction over secret value persistence so tests run without touching the OS keyring.
pub trait SecretBackend: Send + Sync {
    fn put(&self, project_root: &Path, secret_id: &str, value: &str) -> Result<()>;
    fn get(&self, project_root: &Path, secret_id: &str) -> Result<String>;
    fn delete(&self, project_root: &Path, secret_id: &str) -> Result<()>;
}

/// Validates a secret id before using it as a filename or keyring key.
pub fn is_safe_secret_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

impl Store {
    pub fn secret_metas(&self) -> Result<Vec<SecretMeta>> {
        self.list(SECRET_META_KIND)
    }

    pub fn save_secret_meta(&self, meta: &SecretMeta) -> Result<SecretMeta> {
        let name = meta.name.trim();
        if name.is_empty() {
            return Err(Error::Validation("name_required"));
        }
        let mut saved = meta.clone();
        if saved.id.is_empty() {
            let slug: String = name
                .to_ascii_lowercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect();
            let trimmed = slug.trim_matches('-');
            let prefix = if trimmed.is_empty() {
                "secret"
            } else {
                trimmed
            };
            saved.id = self.new_id(&format!("sec-{}", &prefix[..prefix.len().min(24)]))?;
        }
        if !is_safe_secret_id(&saved.id) {
            return Err(Error::Validation("unsafe_path"));
        }
        saved.name = name.to_owned();
        saved.description = saved.description.trim().to_owned();
        let now = self.now()?;
        if saved.created_at.is_empty() {
            saved.created_at = now.clone();
        }
        saved.updated_at = now;
        self.put(SECRET_META_KIND, &saved.id, &saved)?;
        Ok(saved)
    }

    pub fn delete_secret_meta(&self, id: &str) -> Result<()> {
        self.remove(SECRET_META_KIND, id)
    }
}

/// In-memory secret store for tests (never writes secrets to disk).
#[derive(Default)]
pub struct InMemorySecrets {
    map: Mutex<BTreeMap<String, String>>,
}

impl InMemorySecrets {
    #[cfg(test)]
    pub fn seed(&self, project_root: &Path, secret_id: &str, value: &str) {
        let _ = self.put(project_root, secret_id, value);
    }

    fn key(project_root: &Path, secret_id: &str) -> String {
        format!("{}::{secret_id}", project_root.display())
    }
}

impl SecretBackend for InMemorySecrets {
    fn put(&self, project_root: &Path, secret_id: &str, value: &str) -> Result<()> {
        if !is_safe_secret_id(secret_id) {
            return Err(Error::Validation("unsafe_path"));
        }
        self.map
            .lock()
            .unwrap()
            .insert(Self::key(project_root, secret_id), value.to_owned());
        Ok(())
    }

    fn get(&self, project_root: &Path, secret_id: &str) -> Result<String> {
        self.map
            .lock()
            .unwrap()
            .get(&Self::key(project_root, secret_id))
            .cloned()
            .ok_or(Error::Validation("secret_not_found"))
    }

    fn delete(&self, project_root: &Path, secret_id: &str) -> Result<()> {
        self.map
            .lock()
            .unwrap()
            .remove(&Self::key(project_root, secret_id));
        Ok(())
    }
}

/// Default OS-backed secret store implementation.
#[derive(Default)]
pub struct OsSecrets;

#[cfg(target_os = "windows")]
mod os_impl {
    use std::ffi::c_void;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::ptr;

    use super::{SECRETS_DIR, is_safe_secret_id};
    use crate::error::{Error, Result};
    use crate::project;

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    #[cfg_attr(not(test), allow(dead_code))]
    #[link(name = "crypt32")]
    unsafe extern "system" {
        fn CryptProtectData(
            p_data_in: *const DataBlob,
            sz_data_descr: *const u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *mut c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
        fn CryptUnprotectData(
            p_data_in: *const DataBlob,
            ppsz_data_descr: *mut *mut u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *mut c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
    }

    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

    fn secret_path(root: &Path, secret_id: &str) -> Result<PathBuf> {
        if !is_safe_secret_id(secret_id) {
            return Err(Error::Validation("unsafe_path"));
        }
        let dir = root.join(project::DIR).join(SECRETS_DIR);
        if fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(Error::Validation("unsafe_path"));
        }
        fs::create_dir_all(&dir).map_err(|_| Error::Validation("secrets_unavailable"))?;
        let path = dir.join(format!("{secret_id}.bin"));
        if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(Error::Validation("unsafe_path"));
        }
        Ok(path)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>> {
        let input = DataBlob {
            cb_data: u32::try_from(plain.len()).map_err(|_| Error::Validation("policy_invalid"))?,
            pb_data: plain.as_ptr().cast_mut(),
        };
        let mut output = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        // SAFETY: `input` points to valid `plain` bytes for the duration of the call, and
        // `output.pb_data` is allocated by DPAPI and freed with `LocalFree` below.
        let ok = unsafe {
            CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pb_data.is_null() {
            return Err(Error::Validation("secrets_unavailable"));
        }
        let bytes =
            unsafe { std::slice::from_raw_parts(output.pb_data, output.cb_data as usize) }.to_vec();
        unsafe {
            LocalFree(output.pb_data.cast());
        }
        Ok(bytes)
    }

    fn dpapi_unprotect(cipher: &[u8]) -> Result<Vec<u8>> {
        let input = DataBlob {
            cb_data: u32::try_from(cipher.len())
                .map_err(|_| Error::Validation("secrets_unavailable"))?,
            pb_data: cipher.as_ptr().cast_mut(),
        };
        let mut output = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        // SAFETY: `input` points to valid `cipher` bytes for the duration of the call, and
        // `output.pb_data` is freed with `LocalFree`.
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pb_data.is_null() {
            return Err(Error::Validation("secrets_unavailable"));
        }
        let bytes =
            unsafe { std::slice::from_raw_parts(output.pb_data, output.cb_data as usize) }.to_vec();
        unsafe {
            LocalFree(output.pb_data.cast());
        }
        Ok(bytes)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn put(root: &Path, secret_id: &str, value: &str) -> Result<()> {
        let path = secret_path(root, secret_id)?;
        let cipher = dpapi_protect(value.as_bytes())?;
        fs::write(&path, cipher).map_err(|_| Error::Validation("secrets_unavailable"))
    }

    pub fn get(root: &Path, secret_id: &str) -> Result<String> {
        let path = secret_path(root, secret_id)?;
        if !path.is_file() {
            return Err(Error::Validation("secret_not_found"));
        }
        let cipher = fs::read(&path).map_err(|_| Error::Validation("secrets_unavailable"))?;
        let plain = dpapi_unprotect(&cipher)?;
        String::from_utf8(plain).map_err(|_| Error::Validation("secrets_unavailable"))
    }

    pub fn delete(root: &Path, secret_id: &str) -> Result<()> {
        let path = secret_path(root, secret_id)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(Error::Validation("secrets_unavailable")),
        }
    }
}

#[cfg(target_os = "macos")]
mod os_impl {
    use std::io::Write;
    use std::path::Path;
    use std::process::{Command, Stdio};

    use super::is_safe_secret_id;
    use crate::error::{Error, Result};

    fn account(root: &Path, secret_id: &str) -> String {
        format!("{}:{secret_id}", root.display())
    }

    fn escape_security_arg(raw: &str) -> String {
        raw.replace('\\', "\\\\").replace('"', "\\\"")
    }

    pub fn put(root: &Path, secret_id: &str, value: &str) -> Result<()> {
        if !is_safe_secret_id(secret_id) {
            return Err(Error::Validation("unsafe_path"));
        }
        if value.contains(['\r', '\n']) {
            return Err(Error::Validation("secrets_unavailable"));
        }
        let line = format!(
            "add-generic-password -U -s \"saio-project-secret\" -a \"{}\" -w \"{}\"\n",
            escape_security_arg(&account(root, secret_id)),
            escape_security_arg(value)
        );
        let mut child = Command::new("/usr/bin/security")
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Error::Validation("secrets_unavailable"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(line.as_bytes())
                .map_err(|_| Error::Validation("secrets_unavailable"))?;
        }
        let status = child
            .wait()
            .map_err(|_| Error::Validation("secrets_unavailable"))?;
        if status.success() {
            Ok(())
        } else {
            Err(Error::Validation("secrets_unavailable"))
        }
    }

    pub fn get(root: &Path, secret_id: &str) -> Result<String> {
        if !is_safe_secret_id(secret_id) {
            return Err(Error::Validation("unsafe_path"));
        }
        let output = Command::new("/usr/bin/security")
            .args([
                "find-generic-password",
                "-s",
                "saio-project-secret",
                "-a",
                &account(root, secret_id),
                "-w",
            ])
            .output()
            .map_err(|_| Error::Validation("secrets_unavailable"))?;
        if !output.status.success() {
            return Err(Error::Validation("secret_not_found"));
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .trim_end_matches(['\r', '\n'])
            .to_owned())
    }

    pub fn delete(root: &Path, secret_id: &str) -> Result<()> {
        if !is_safe_secret_id(secret_id) {
            return Err(Error::Validation("unsafe_path"));
        }
        let status = Command::new("/usr/bin/security")
            .args([
                "delete-generic-password",
                "-s",
                "saio-project-secret",
                "-a",
                &account(root, secret_id),
            ])
            .status()
            .map_err(|_| Error::Validation("secrets_unavailable"))?;
        // Exit code 44 is errSecItemNotFound on macOS Keychain.
        if status.success() || status.code() == Some(44) {
            Ok(())
        } else {
            Err(Error::Validation("secrets_unavailable"))
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
mod os_impl {
    use std::io::Write;
    use std::path::Path;
    use std::process::{Command, Stdio};

    use super::is_safe_secret_id;
    use crate::error::{Error, Result};

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn put(root: &Path, secret_id: &str, value: &str) -> Result<()> {
        if !is_safe_secret_id(secret_id) {
            return Err(Error::Validation("unsafe_path"));
        }
        let mut child = Command::new("secret-tool")
            .args([
                "store",
                "--label",
                "SAIO project secret",
                "saio-project",
                &root.display().to_string(),
                "saio-secret",
                secret_id,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Error::Validation("secrets_unavailable"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(value.as_bytes())
                .map_err(|_| Error::Validation("secrets_unavailable"))?;
        }
        let status = child
            .wait()
            .map_err(|_| Error::Validation("secrets_unavailable"))?;
        if status.success() {
            Ok(())
        } else {
            Err(Error::Validation("secrets_unavailable"))
        }
    }

    pub fn get(root: &Path, secret_id: &str) -> Result<String> {
        if !is_safe_secret_id(secret_id) {
            return Err(Error::Validation("unsafe_path"));
        }
        let output = Command::new("secret-tool")
            .args([
                "lookup",
                "saio-project",
                &root.display().to_string(),
                "saio-secret",
                secret_id,
            ])
            .output()
            .map_err(|_| Error::Validation("secrets_unavailable"))?;
        if !output.status.success() {
            return Err(Error::Validation("secret_not_found"));
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .trim_end_matches(['\r', '\n'])
            .to_owned())
    }

    pub fn delete(root: &Path, secret_id: &str) -> Result<()> {
        if !is_safe_secret_id(secret_id) {
            return Err(Error::Validation("unsafe_path"));
        }
        let status = Command::new("secret-tool")
            .args([
                "clear",
                "saio-project",
                &root.display().to_string(),
                "saio-secret",
                secret_id,
            ])
            .status()
            .map_err(|_| Error::Validation("secrets_unavailable"))?;
        if status.success() {
            Ok(())
        } else {
            Err(Error::Validation("secrets_unavailable"))
        }
    }
}

impl SecretBackend for OsSecrets {
    fn put(&self, project_root: &Path, secret_id: &str, value: &str) -> Result<()> {
        os_impl::put(project_root, secret_id, value)
    }

    fn get(&self, project_root: &Path, secret_id: &str) -> Result<String> {
        os_impl::get(project_root, secret_id)
    }

    fn delete(&self, project_root: &Path, secret_id: &str) -> Result<()> {
        os_impl::delete(project_root, secret_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::Scratch;

    #[test]
    fn in_memory_and_secret_meta_roundtrip() {
        let store = crate::store::tests::memory();
        let meta = store
            .save_secret_meta(&SecretMeta {
                name: "Discord Alerts".into(),
                description: "Webhook URL".into(),
                ..SecretMeta::default()
            })
            .unwrap();
        assert!(is_safe_secret_id(&meta.id));
        let root = Scratch::new("mem-secrets");
        let backend = InMemorySecrets::default();
        backend
            .put(&root.0, &meta.id, "https://discord.com/api/webhooks/1/tok")
            .unwrap();
        assert_eq!(
            backend.get(&root.0, &meta.id).unwrap(),
            "https://discord.com/api/webhooks/1/tok"
        );
        backend.delete(&root.0, &meta.id).unwrap();
        assert_eq!(
            backend.get(&root.0, &meta.id),
            Err(Error::Validation("secret_not_found"))
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_dpapi_encrypts_and_decrypts_secret_file() {
        let root = Scratch::new("dpapi-secrets");
        std::fs::create_dir_all(root.0.join(crate::project::DIR)).unwrap();
        let backend = OsSecrets;
        let plain = "https://discord.com/api/webhooks/42/super-secret";
        backend.put(&root.0, "sec-test", plain).unwrap();
        let raw = std::fs::read(
            root.0
                .join(crate::project::DIR)
                .join(SECRETS_DIR)
                .join("sec-test.bin"),
        )
        .unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("super-secret"));
        assert_eq!(backend.get(&root.0, "sec-test").unwrap(), plain);
        backend.delete(&root.0, "sec-test").unwrap();
        assert_eq!(
            backend.get(&root.0, "sec-test"),
            Err(Error::Validation("secret_not_found"))
        );
    }
}
