// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Current-user DPAPI, not Windows Credential Manager. No interactive prompts.

use anyhow::{Result, ensure};
use windows::{
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    },
    core::PCWSTR,
};
use zeroize::{Zeroize, Zeroizing};

// Bind this specific provider's file to its purpose. This is not a secret.
const PURPOSE: &[u8] = b"Sovpet/DeepSeek/v1";

fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    }
}

pub(crate) fn protect(key: &str) -> Result<Zeroizing<Vec<u8>>> {
    transform(key.as_bytes(), true)
}

pub(crate) fn unprotect(bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    transform(bytes, false)
}

fn transform(bytes: &[u8], protect: bool) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(!bytes.is_empty() && bytes.len() <= 16 * 1024);
    let input = blob(bytes);
    let purpose = blob(PURPOSE);
    let mut output = CRYPT_INTEGER_BLOB::default();
    // Both calls treat the input and optional entropy as read-only. Windows
    // allocates the result; wipe it before returning the allocation to LocalFree.
    unsafe {
        if protect {
            CryptProtectData(
                &input,
                PCWSTR::null(),
                Some(&purpose),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )?;
        } else {
            CryptUnprotectData(
                &input,
                None,
                Some(&purpose),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )?;
        }
        ensure!(!output.pbData.is_null());
        let data = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let copy = Zeroizing::new(data.to_vec());
        data.zeroize();
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        Ok(copy)
    }
}
