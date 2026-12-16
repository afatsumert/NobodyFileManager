use crate::{i18n::text as tr, shortcuts::Apartment};
use std::{ffi::c_void, io, os::windows::ffi::OsStrExt, path::Path, ptr::{null, null_mut}};
use windows::{
    Win32::{System::Com::CoTaskMemFree, UI::Shell::PropertiesSystem::{
        GPS_DEFAULT, IPropertyDescription, IPropertyStore, PDFF_DEFAULT, PROPERTYKEY,
        PSGetPropertyDescription, SHGetPropertyStoreFromParsingName,
    }},
    core::{Interface, PCWSTR, PWSTR},
};
use windows_sys::Win32::{
    Foundation::{GetLastError, LocalFree},
    Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, DACL_SECURITY_INFORMATION, GetAce, INHERITED_ACE,
        LookupAccountSidW, OWNER_SECURITY_INFORMATION, PSID,
        Authorization::{ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT},
        Cryptography::{
            CERT_CONTEXT, CERT_INFO, CERT_NAME_ISSUER_FLAG, CERT_NAME_SIMPLE_DISPLAY_TYPE,
            CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED, CERT_QUERY_FORMAT_FLAG_ALL,
            CERT_QUERY_OBJECT_FILE, CMSG_SIGNER_CERT_INFO_PARAM, CMSG_SIGNER_COUNT_PARAM,
            CertCloseStore, CertFreeCertificateContext, CertGetNameStringW,
            CertGetSubjectCertificateFromStore, CryptMsgClose, CryptMsgGetParam, CryptQueryObject,
        },
    },
    Storage::FileSystem::{FILE_ALL_ACCESS, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE},
    System::SystemServices::{ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE},
};

pub type Rows = Vec<(String, String)>;

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn com_text(value: PWSTR) -> Option<String> {
    if value.is_null() {
        return None;
    }
    // Property descriptions allocate these strings with the COM task allocator.
    let result = unsafe { value.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(value.0.cast())) };
    result.filter(|value| !value.trim().is_empty())
}

pub fn details(path: &Path) -> io::Result<Rows> {
    let _apartment = Apartment::new()?;
    let path = wide(path);
    let store: IPropertyStore = unsafe {
        SHGetPropertyStoreFromParsingName(PCWSTR(path.as_ptr()), None, GPS_DEFAULT)
    }.map_err(io::Error::other)?;
    let count = unsafe { store.GetCount() }.map_err(io::Error::other)?;
    let mut fields = Vec::new();
    for index in 0..count {
        let mut key = PROPERTYKEY::default();
        if unsafe { store.GetAt(index, &mut key) }.is_err() {
            continue;
        }
        let mut description = null_mut();
        if unsafe { PSGetPropertyDescription(&key, &IPropertyDescription::IID, &mut description) }.is_err()
            || description.is_null()
        {
            continue;
        }
        let description = unsafe { IPropertyDescription::from_raw(description) };
        let canonical = unsafe { description.GetCanonicalName() }.ok().and_then(com_text);
        // Avoid surfacing internal Shell paths and implementation-specific flags.
        let Some(canonical) = canonical.filter(|name| {
            name.starts_with("System.") && !matches!(name.as_str(),
                "System.ParsingPath" | "System.ParsingName" | "System.NamespaceCLSID"
                | "System.ItemUrl" | "System.ItemPathDisplayNarrow" | "System.Shell.SFGAOFlagsStrings")
        }) else { continue };
        let Ok(value) = (unsafe { store.GetValue(&key) }) else { continue };
        let name = unsafe { description.GetDisplayName() }.ok().and_then(com_text);
        let text = unsafe { description.FormatForDisplay(&value, PDFF_DEFAULT) }.ok().and_then(com_text);
        if let (Some(name), Some(text)) = (name, text) {
            fields.push((canonical, name, text));
        }
    }
    fields.sort_by(|a, b| a.0.cmp(&b.0));
    let mut rows = Rows::new();
    for (_, name, text) in fields {
        if !rows.iter().any(|(label, value)| *label == name && *value == text) {
            rows.push((name, text));
        }
    }
    Ok(rows)
}

struct LocalMemory(*mut c_void);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

fn account_name(sid: PSID) -> Option<String> {
    if sid.is_null() {
        return None;
    }
    let (mut name_len, mut domain_len, mut kind) = (0, 0, 0);
    unsafe { LookupAccountSidW(null(), sid, null_mut(), &mut name_len, null_mut(), &mut domain_len, &mut kind) };
    if name_len > 0 {
        let mut name = vec![0; name_len as usize];
        let mut domain = vec![0; domain_len as usize];
        let ok = unsafe {
            LookupAccountSidW(null(), sid, name.as_mut_ptr(), &mut name_len,
                domain.as_mut_ptr(), &mut domain_len, &mut kind)
        };
        if ok != 0 {
            let name = text_until_nul(&name);
            let domain = text_until_nul(&domain);
            return Some(if domain.is_empty() { name } else { format!("{domain}\\{name}") });
        }
    }
    let mut sid_string = null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut sid_string) } == 0 {
        return None;
    }
    let _memory = LocalMemory(sid_string.cast());
    unsafe { PWSTR(sid_string).to_string() }.ok()
}

pub fn security(path: &Path) -> io::Result<Rows> {
    let path = wide(path);
    let (mut owner, mut acl, mut descriptor) = (null_mut(), null_mut(), null_mut());
    let status = unsafe {
        GetNamedSecurityInfoW(path.as_ptr(), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner, null_mut(), &mut acl, null_mut(), &mut descriptor)
    };
    let _descriptor = LocalMemory(descriptor);
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let mut rows = Rows::new();
    if let Some(owner) = account_name(owner) {
        rows.push((tr("properties_owner").to_owned(), owner));
    }
    let Some(acl) = (unsafe { acl.as_ref() }) else {
        rows.push((tr("properties_access").to_owned(), tr("properties_no_acl").to_owned()));
        return Ok(rows);
    };
    for index in 0..u32::from(acl.AceCount) {
        let mut ace = null_mut();
        if unsafe { GetAce(acl, index, &mut ace) } == 0 || ace.is_null() {
            continue;
        }
        // Allow and deny entries share the same header, mask and inline SID layout.
        let header = unsafe { &*ace.cast::<ACE_HEADER>() };
        let disposition = match u32::from(header.AceType) {
            ACCESS_ALLOWED_ACE_TYPE => tr("properties_allow"),
            ACCESS_DENIED_ACE_TYPE => tr("properties_deny"),
            _ => continue,
        };
        if usize::from(header.AceSize) < std::mem::size_of::<ACCESS_ALLOWED_ACE>() {
            continue;
        }
        let entry = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
        let sid = std::ptr::addr_of!(entry.SidStart).cast_mut().cast();
        let Some(account) = account_name(sid) else { continue };
        let mut access = Vec::new();
        if entry.Mask & FILE_ALL_ACCESS == FILE_ALL_ACCESS {
            access.push(tr("properties_full_control"));
        } else {
            for (flag, label) in [
                (FILE_GENERIC_READ, tr("properties_read")),
                (FILE_GENERIC_WRITE, tr("properties_write")),
                (FILE_GENERIC_EXECUTE, tr("properties_execute")),
            ] {
                if entry.Mask & flag == flag {
                    access.push(label);
                }
            }
            if access.is_empty() {
                access.push(tr("properties_special_access"));
            }
        }
        if u32::from(header.AceFlags) & INHERITED_ACE != 0 {
            access.push(tr("properties_inherited"));
        }
        rows.push((account, format!("{disposition} · {}", access.join(", "))));
    }
    Ok(rows)
}

fn text_until_nul(text: &[u16]) -> String {
    let end = text.iter().position(|&unit| unit == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

struct SignatureMessage {
    store: *mut c_void,
    message: *mut c_void,
}

impl Drop for SignatureMessage {
    fn drop(&mut self) {
        unsafe {
            if !self.message.is_null() { CryptMsgClose(self.message); }
            if !self.store.is_null() { CertCloseStore(self.store, 0); }
        }
    }
}

pub fn signatures(path: &Path) -> io::Result<Rows> {
    let path = wide(path);
    let mut signature = SignatureMessage { store: null_mut(), message: null_mut() };
    let mut encoding = 0;
    let ok = unsafe {
        CryptQueryObject(CERT_QUERY_OBJECT_FILE, path.as_ptr().cast(), CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED,
            CERT_QUERY_FORMAT_FLAG_ALL, 0, &mut encoding, null_mut(), null_mut(),
            &mut signature.store, &mut signature.message, null_mut())
    };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        return if code == 0x80092009 { Ok(Vec::new()) } else { Err(io::Error::from_raw_os_error(code as i32)) };
    }
    let mut count = 0_u32;
    let mut count_size = std::mem::size_of_val(&count) as u32;
    if unsafe { CryptMsgGetParam(signature.message, CMSG_SIGNER_COUNT_PARAM, 0,
        (&mut count as *mut u32).cast(), &mut count_size) } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut rows = Rows::new();
    for index in 0..count {
        let mut bytes = 0;
        if unsafe { CryptMsgGetParam(signature.message, CMSG_SIGNER_CERT_INFO_PARAM, index, null_mut(), &mut bytes) } == 0 {
            continue;
        }
        // CERT_INFO contains pointer-sized fields and must be suitably aligned.
        let mut info = vec![0_usize; (bytes as usize).div_ceil(std::mem::size_of::<usize>())];
        if unsafe { CryptMsgGetParam(signature.message, CMSG_SIGNER_CERT_INFO_PARAM, index,
            info.as_mut_ptr().cast(), &mut bytes) } == 0 || (bytes as usize) < std::mem::size_of::<CERT_INFO>()
        {
            continue;
        }
        let cert = unsafe { CertGetSubjectCertificateFromStore(signature.store, encoding, info.as_ptr().cast()) };
        if !cert.is_null() {
            if let Some(name) = cert_name(cert, 0) {
                rows.push((tr("properties_signer").to_owned(), name));
            }
            if let Some(issuer) = cert_name(cert, CERT_NAME_ISSUER_FLAG) {
                rows.push((tr("properties_issuer").to_owned(), issuer));
            }
            unsafe { CertFreeCertificateContext(cert) };
        }
    }
    Ok(rows)
}

fn cert_name(cert: *const CERT_CONTEXT, flags: u32) -> Option<String> {
    let count = unsafe { CertGetNameStringW(cert, CERT_NAME_SIMPLE_DISPLAY_TYPE, flags, null(), null_mut(), 0) };
    if count <= 1 {
        return None;
    }
    let mut name = vec![0; count as usize];
    let read = unsafe { CertGetNameStringW(cert, CERT_NAME_SIMPLE_DISPLAY_TYPE, flags, null(), name.as_mut_ptr(), count) };
    (read > 1).then(|| text_until_nul(&name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_windows_properties_security_and_unsigned_state() {
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().join("Windows-metadata-test.txt");
        std::fs::write(&path, "NFM").unwrap();
        let details = details(&path).unwrap();
        assert!(details.iter().any(|(_, value)| value.contains("Windows-metadata-test")));
        let security = security(&path).unwrap();
        assert!(!security.is_empty());
        assert!(signatures(&path).unwrap().is_empty());
    }
}
