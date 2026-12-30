// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Read only the generic credential the user added through Windows Credential Manager.

use windows::{
    Win32::Security::Credentials::{
        CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_TYPE_GENERIC, CredFree, CredReadW,
    },
    core::w,
};

pub(crate) fn deepseek_key() -> Option<String> {
    let mut raw = std::ptr::null_mut();
    unsafe {
        CredReadW(w!("Sovpet/DeepSeek"), CRED_TYPE_GENERIC, None, &mut raw).ok()?;
        // CredReadW owns the blob and the enclosing structure in one allocation.
        let credential = &*raw;
        let size = credential.CredentialBlobSize;
        let key = if credential.CredentialBlob.is_null() || size > CRED_MAX_CREDENTIAL_BLOB_SIZE {
            None
        } else {
            decode(std::slice::from_raw_parts(
                credential.CredentialBlob,
                size as usize,
            ))
        };
        CredFree(raw.cast());
        key
    }
}

fn decode(blob: &[u8]) -> Option<String> {
    // Passwords saved by the Windows UI are UTF-16LE. Never interpret arbitrary
    // generic credential data as header text, even if it has the right target.
    if !blob.len().is_multiple_of(2) {
        return None;
    }
    let blob = blob.strip_suffix(&[0, 0]).unwrap_or(blob);
    if blob.is_empty()
        || !blob
            .chunks_exact(2)
            .all(|p| p[1] == 0 && p[0].is_ascii_graphic())
    {
        return None;
    }
    Some(blob.chunks_exact(2).map(|p| char::from(p[0])).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_nonempty_printable_passwords_from_the_windows_ui() {
        assert_eq!(decode(b"a\0-\0b\0").as_deref(), Some("a-b"));
        assert_eq!(decode(b"a\0\0\0").as_deref(), Some("a"));
        for blob in [
            b"".as_slice(),
            b"\0\0",
            b"x",
            b"x\0\r\0\n\0",
            b" \0",
            b"\x01\xd8",
            b"x\0\0\0y\0",
        ] {
            assert!(decode(blob).is_none());
        }
    }
}
