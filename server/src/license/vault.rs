use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

use crate::{Error, Result};

#[cfg(windows)]
pub fn protect(value: &[u8]) -> Result<String> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB},
    };

    let size = u32::try_from(value.len())
        .map_err(|_| Error::Config("license secret is too large".into()))?;
    let mut input = CRYPT_INTEGER_BLOB {
        cbData: size,
        pbData: value.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let protected = unsafe {
        CryptProtectData(
            &mut input,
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
    let mut input = CRYPT_INTEGER_BLOB {
        cbData: size,
        pbData: bytes.as_mut_ptr(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let unprotected = unsafe {
        CryptUnprotectData(
            &mut input,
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
pub fn protect(_value: &[u8]) -> Result<String> {
    Err(Error::Config(
        "license secret storage is currently available only on Windows".into(),
    ))
}

#[cfg(not(windows))]
pub fn unprotect(_value: &str) -> Result<Vec<u8>> {
    Err(Error::Config(
        "license secret storage is currently available only on Windows".into(),
    ))
}
