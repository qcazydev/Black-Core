//! Keys are scoped to one provider and one normalized endpoint, even for custom hosts.
//! Never send a credential back to the WebView.
use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_NOT_FOUND},
    Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
        CRED_TYPE_GENERIC,
    },
};

fn target(provider: &str, base: &str) -> Vec<u16> {
    // WinCred compares targets case-insensitively. Hex keeps case-sensitive URL paths distinct.
    let endpoint: String = base.bytes().map(|b| format!("{b:02x}")).collect();
    format!("BlackCore/API/{provider}/{endpoint}")
        .encode_utf16()
        .chain([0])
        .collect()
}

fn last_error() -> Result<(), String> {
    let code = unsafe { GetLastError() };
    if code == ERROR_NOT_FOUND {
        return Ok(());
    }
    Err(format!(
        "Диспетчер учётных данных Windows недоступен. Код {code}."
    ))
}

pub(super) fn read(provider: &str, base: &str) -> Result<Option<String>, String> {
    let id = target(provider, base);
    let mut entry = std::ptr::null_mut();
    // SAFETY: id is NUL terminated. Windows owns the returned buffer until CredFree.
    unsafe {
        if CredReadW(id.as_ptr(), CRED_TYPE_GENERIC, 0, &mut entry) == 0 {
            last_error()?;
            return Ok(None);
        }
        let value = if (*entry).CredentialBlob.is_null() || (*entry).CredentialBlobSize == 0 {
            None
        } else {
            let bytes = std::slice::from_raw_parts_mut(
                (*entry).CredentialBlob,
                (*entry).CredentialBlobSize as usize,
            );
            let key = String::from_utf8(bytes.to_vec());
            bytes.fill(0);
            Some(key)
        };
        CredFree(entry.cast());
        value
            .transpose()
            .map_err(|_| "Сохранённый ключ повреждён. Введите его заново.".into())
    }
}

pub(super) fn set(provider: &str, base: &str, key: &str) -> Result<(), String> {
    let mut id = target(provider, base);
    if key.is_empty() {
        if unsafe { CredDeleteW(id.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            last_error()?;
        }
        return Ok(());
    }
    if key.len() > 2560 || !key.bytes().all(|c| c.is_ascii_graphic()) {
        return Err("Проверьте длину ключа и отсутствие пробелов.".into());
    }
    let mut user: Vec<u16> = provider.encode_utf16().chain([0]).collect();
    let mut bytes = key.as_bytes().to_vec();
    let cred = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        TargetName: id.as_mut_ptr(),
        UserName: user.as_mut_ptr(),
        CredentialBlob: bytes.as_mut_ptr(),
        CredentialBlobSize: bytes.len() as u32,
        ..Default::default()
    };
    // SAFETY: both UTF-16 strings and the exact-sized blob outlive the non-retaining call.
    let result = unsafe { CredWriteW(&cred, 0) };
    let error = if result == 0 {
        Some(unsafe { GetLastError() })
    } else {
        None
    };
    bytes.fill(0);
    match error {
        Some(code) => Err(format!("Не удалось сохранить ключ в Windows. Код {code}.")),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Creates and removes a unique temporary WinCred entry for the current Windows user"]
    fn wincred_round_trip() {
        struct Entry(String);
        impl Drop for Entry {
            fn drop(&mut self) {
                let _ = set("test", &self.0, "");
            }
        }
        let entry = Entry(format!("https://example.invalid/{}", uuid::Uuid::new_v4()));
        let secret = uuid::Uuid::new_v4().to_string();
        assert!(read("test", &entry.0).unwrap().is_none());
        set("test", &entry.0, &secret).unwrap();
        assert!(read("test", &entry.0).unwrap().as_ref() == Some(&secret));
        assert!(read("test", &entry.0.to_uppercase()).unwrap().is_none());
        set("test", &entry.0, "").unwrap();
        assert!(read("test", &entry.0).unwrap().is_none());
    }
}
