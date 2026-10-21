use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

use crate::{Error, Result};

#[cfg(any(not(windows), test))]
use ring::{
    aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM},
    rand::{SecureRandom, SystemRandom},
};

#[cfg(any(not(windows), test))]
const FORMAT_PREFIX: &str = "v1:";
#[cfg(any(not(windows), test))]
const NONCE_LEN: usize = 12;
#[cfg(any(not(windows), test))]
const TAG_LEN: usize = 16;
#[cfg(any(not(windows), test))]
const ASSOCIATED_DATA: &[u8] = b"cursor-way-license-secret:v1";
#[cfg(any(not(windows), test))]
const LICENSE_SECRET_KEY: [u8; 32] = [
    0x84, 0x4e, 0x45, 0x33, 0x07, 0x32, 0x5d, 0x41, 0x65, 0x15, 0xc2, 0x94, 0x02, 0x8e, 0xa1, 0xd8,
    0xcf, 0x61, 0x13, 0x73, 0x66, 0x68, 0x65, 0xc1, 0x0a, 0x56, 0x6c, 0xe3, 0xae, 0x4a, 0xdf, 0x98,
];

#[cfg(windows)]
pub fn protect(value: &[u8]) -> Result<String> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB},
    };

    let size = u32::try_from(value.len())
        .map_err(|_| Error::Config("license secret is too large".into()))?;
    let input = CRYPT_INTEGER_BLOB {
        cbData: size,
        pbData: value.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let protected = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if protected == 0 {
        return Err(Error::Io(std::io::Error::last_os_error()));
    }
    let bytes =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    unsafe { LocalFree(output.pbData.cast()) };
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

#[cfg(windows)]
pub fn unprotect(value: &str) -> Result<Vec<u8>> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        },
    };

    let mut bytes = URL_SAFE_NO_PAD
        .decode(value)
        .map_err(|_| Error::Config("stored license secret is invalid".into()))?;
    let size = u32::try_from(bytes.len())
        .map_err(|_| Error::Config("stored license secret is too large".into()))?;
    let input = CRYPT_INTEGER_BLOB {
        cbData: size,
        pbData: bytes.as_mut_ptr(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let unprotected = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if unprotected == 0 {
        return Err(Error::Io(std::io::Error::last_os_error()));
    }
    let plaintext =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    unsafe { LocalFree(output.pbData.cast()) };
    Ok(plaintext)
}

#[cfg(not(windows))]
pub fn protect(value: &[u8]) -> Result<String> {
    encrypt_secret(value)
}

#[cfg(not(windows))]
pub fn unprotect(value: &str) -> Result<Vec<u8>> {
    decrypt_secret(value)
}

#[cfg(any(not(windows), test))]
fn encrypt_secret(value: &[u8]) -> Result<String> {
    let mut nonce_bytes = [0; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce_bytes)
        .map_err(|_| Error::Config("无法生成授权加密随机数".into()))?;

    let key = encryption_key()?;
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let mut ciphertext = value.to_vec();
    key.seal_in_place_append_tag(nonce, Aad::from(ASSOCIATED_DATA), &mut ciphertext)
        .map_err(|_| Error::Config("无法加密本地授权密钥".into()))?;

    let mut payload = nonce_bytes.to_vec();
    payload.extend_from_slice(&ciphertext);
    Ok(format!(
        "{FORMAT_PREFIX}{}",
        URL_SAFE_NO_PAD.encode(payload)
    ))
}

#[cfg(any(not(windows), test))]
fn decrypt_secret(value: &str) -> Result<Vec<u8>> {
    let encoded = value
        .strip_prefix(FORMAT_PREFIX)
        .ok_or_else(invalid_secret_error)?;
    let payload = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| invalid_secret_error())?;
    if payload.len() < NONCE_LEN + TAG_LEN {
        return Err(invalid_secret_error());
    }

    let nonce_bytes: [u8; NONCE_LEN] = payload[..NONCE_LEN]
        .try_into()
        .map_err(|_| invalid_secret_error())?;
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let key = encryption_key()?;
    let mut ciphertext = payload[NONCE_LEN..].to_vec();
    let plaintext = key
        .open_in_place(nonce, Aad::from(ASSOCIATED_DATA), &mut ciphertext)
        .map_err(|_| invalid_secret_error())?;
    Ok(plaintext.to_vec())
}

#[cfg(any(not(windows), test))]
fn encryption_key() -> Result<LessSafeKey> {
    let key = UnboundKey::new(&AES_256_GCM, &LICENSE_SECRET_KEY)
        .map_err(|_| Error::Config("内置授权加密密钥无效".into()))?;
    Ok(LessSafeKey::new(key))
}

#[cfg(any(not(windows), test))]
fn invalid_secret_error() -> Error {
    Error::Config("本地授权密钥无法解密，请重新激活".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypts_and_decrypts_license_secret() {
        let plaintext = br#"{"access_token":"test-token","refresh_token":"refresh"}"#;
        let encrypted = encrypt_secret(plaintext).unwrap();

        assert!(encrypted.starts_with(FORMAT_PREFIX));
        assert_ne!(encrypted.as_bytes(), &plaintext[..]);
        assert_eq!(
            decrypt_secret(&encrypted).unwrap().as_slice(),
            &plaintext[..]
        );
    }

    #[test]
    fn encryption_uses_a_fresh_nonce() {
        let first = encrypt_secret(b"same secret").unwrap();
        let second = encrypt_secret(b"same secret").unwrap();

        assert_ne!(first, second);
        assert_eq!(
            decrypt_secret(&first).unwrap().as_slice(),
            &b"same secret"[..]
        );
        assert_eq!(
            decrypt_secret(&second).unwrap().as_slice(),
            &b"same secret"[..]
        );
    }

    #[test]
    fn rejects_tampered_or_unsupported_ciphertext() {
        let encrypted = encrypt_secret(b"license secret").unwrap();
        let mut payload = URL_SAFE_NO_PAD
            .decode(encrypted.strip_prefix(FORMAT_PREFIX).unwrap())
            .unwrap();
        let last = payload.len() - 1;
        payload[last] ^= 1;
        let tampered = format!("{FORMAT_PREFIX}{}", URL_SAFE_NO_PAD.encode(payload));

        assert!(decrypt_secret(&tampered).is_err());
        assert!(decrypt_secret("v2:unsupported").is_err());
        assert!(decrypt_secret("v1:not-base64!").is_err());
    }
}
