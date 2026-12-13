use anyhow::{Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD};

const PREFIX: &str = "encrypted:alyp1:";

pub fn available() -> bool {
    cfg!(any(windows, target_os = "macos"))
}

pub fn supported(value: &str) -> bool {
    value.starts_with(PREFIX)
}

pub fn protect(token: &str) -> Result<String> {
    let sealed = platform::seal(token.as_bytes())?;
    Ok(format!("{PREFIX}{}", STANDARD.encode(sealed)))
}

pub fn read(stored: &str, label: &str) -> Result<String> {
    if let Some(raw) = stored.strip_prefix(PREFIX)
        && let Ok(data) = STANDARD.decode(raw)
        && let Ok(clear) = platform::open(&data)
        && let Ok(token) = String::from_utf8(clear)
    {
        return Ok(token);
    }
    bail!("Enter your {label} again to use it on this computer.")
}

#[cfg(windows)]
mod platform {
    use anyhow::{Result, ensure};
    use std::{
        ptr::{null, null_mut},
        slice,
    };
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };

    pub fn seal(data: &[u8]) -> Result<Vec<u8>> {
        transform(data, false)
    }
    pub fn open(data: &[u8]) -> Result<Vec<u8>> {
        transform(data, true)
    }
    fn transform(data: &[u8], decrypt: bool) -> Result<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB {
            cbData: data.len().try_into()?,
            pbData: data.as_ptr().cast_mut(),
        };
        let mut output = CRYPT_INTEGER_BLOB::default();
        let flags = CRYPTPROTECT_UI_FORBIDDEN;
        unsafe {
            let ok = if decrypt {
                CryptUnprotectData(
                    &input,
                    null_mut(),
                    null(),
                    null(),
                    null(),
                    flags,
                    &mut output,
                )
            } else {
                CryptProtectData(&input, null(), null(), null(), null(), flags, &mut output)
            };
            ensure!(
                ok != 0 && !output.pbData.is_null(),
                "Secure storage is unavailable."
            );
            let bytes = slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
            let result = bytes.to_vec();
            if decrypt {
                bytes.fill(0);
            }
            LocalFree(output.pbData.cast());
            Ok(result)
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use anyhow::{Result, anyhow, ensure};
    use ring::{
        aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
        rand::{SecureRandom, SystemRandom},
    };
    use security_framework::passwords::{get_generic_password, set_generic_password};
    use std::sync::Mutex;

    const SERVICE: &str = "com.alyp.desktop";
    const ACCOUNT: &str = "Alyp workspace";
    static LOCK: Mutex<()> = Mutex::new(());

    fn unavailable<T>(_: T) -> anyhow::Error {
        anyhow!("Secure storage is unavailable.")
    }

    fn key(create: bool) -> Result<LessSafeKey> {
        let _lock = LOCK.lock().map_err(unavailable)?;
        let bytes = match get_generic_password(SERVICE, ACCOUNT) {
            Ok(raw) => raw,
            Err(e) if create && e.code() == -25300 => {
                let mut raw = vec![0; 32];
                SystemRandom::new().fill(&mut raw).map_err(unavailable)?;
                set_generic_password(SERVICE, ACCOUNT, &raw)?;
                raw
            }
            Err(e) => return Err(e.into()),
        };
        Ok(LessSafeKey::new(
            UnboundKey::new(&AES_256_GCM, &bytes).map_err(unavailable)?,
        ))
    }
    pub fn seal(data: &[u8]) -> Result<Vec<u8>> {
        let mut nonce = [0; 12];
        SystemRandom::new().fill(&mut nonce).map_err(unavailable)?;
        let mut bytes = data.to_owned();
        key(true)?
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::empty(),
                &mut bytes,
            )
            .map_err(unavailable)?;
        let mut result = nonce.to_vec();
        result.extend(bytes);
        Ok(result)
    }
    pub fn open(data: &[u8]) -> Result<Vec<u8>> {
        ensure!(data.len() >= 28, "Invalid workspace value");
        let (nonce, bytes) = data.split_at(12);
        let mut bytes = bytes.to_owned();
        Ok(key(false)?
            .open_in_place(
                Nonce::try_assume_unique_for_key(nonce).map_err(unavailable)?,
                Aad::empty(),
                &mut bytes,
            )
            .map_err(unavailable)?
            .to_vec())
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    pub fn seal(_: &[u8]) -> anyhow::Result<Vec<u8>> {
        anyhow::bail!("Secure storage is unavailable.")
    }
    pub use seal as open;
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn protects_keys_and_never_uses_an_unreadable_value() -> Result<()> {
        let value = protect("alyp-test-value")?;
        assert!(!value.contains("alyp-test-value"));
        assert_eq!(read(&value, "test")?, "alyp-test-value");
        assert!(read("encrypted:alyp1:AA==", "test").is_err());
        assert!(read("encrypted:old-format", "test").is_err());
        Ok(())
    }
}
