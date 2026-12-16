use std::{
    collections::{HashMap, HashSet},
    ffi::c_void,
    os::windows::ffi::OsStrExt,
    path::Path,
    process::Command as ProcessCommand,
    ptr::null_mut,
    sync::{Mutex, OnceLock},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppEntry {
    pub ui_name: String,
    pub handler_name: String,
}

const ASSOC_FILTER_NONE: i32 = 0;
const ASSOC_FILTER_RECOMMENDED: i32 = 1;
const S_OK: i32 = 0;
const COINIT_APARTMENTTHREADED: u32 = 0x2;
const RPC_E_CHANGED_MODE: i32 = -2_147_417_850; // 0x80010106

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const IID_ISHELL_ITEM: Guid = Guid {
    data1: 0x4382_6D1E,
    data2: 0xE718,
    data3: 0x42EE,
    data4: [0xBC, 0x55, 0xA1, 0xE2, 0x61, 0xC3, 0x7B, 0xFE],
};
const BHID_DATA_OBJECT: Guid = Guid {
    data1: 0xB8C0_BD9F,
    data2: 0xED24,
    data3: 0x455C,
    data4: [0x83, 0xE6, 0xD5, 0x39, 0x0C, 0x4F, 0xE8, 0xC4],
};
const IID_IDATA_OBJECT: Guid = Guid {
    data1: 0x0000_010E,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};

#[repr(C)]
struct IUnknownVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct IEnumAssocHandlersVtbl {
    base: IUnknownVtbl,
    next: unsafe extern "system" fn(*mut IEnumAssocHandlers, u32, *mut *mut IAssocHandler, *mut u32) -> i32,
}

#[repr(C)]
struct IEnumAssocHandlers {
    vtbl: *const IEnumAssocHandlersVtbl,
}

#[repr(C)]
struct IAssocHandlerVtbl {
    base: IUnknownVtbl,
    get_name: unsafe extern "system" fn(*mut IAssocHandler, *mut *mut u16) -> i32,
    get_ui_name: unsafe extern "system" fn(*mut IAssocHandler, *mut *mut u16) -> i32,
    get_icon_location: unsafe extern "system" fn(*mut IAssocHandler, *mut *mut u16, *mut i32) -> i32,
    is_recommended: unsafe extern "system" fn(*mut IAssocHandler) -> i32,
    make_default: unsafe extern "system" fn(*mut IAssocHandler, *const u16) -> i32,
    invoke: unsafe extern "system" fn(*mut IAssocHandler, *mut c_void) -> i32,
    create_invoker: unsafe extern "system" fn(*mut IAssocHandler, *mut c_void, *mut *mut c_void) -> i32,
}

#[repr(C)]
struct IAssocHandler {
    vtbl: *const IAssocHandlerVtbl,
}

#[repr(C)]
struct IShellItemVtbl {
    base: IUnknownVtbl,
    bind_to_handler: unsafe extern "system" fn(*mut IShellItem, *mut c_void, *const Guid, *const Guid, *mut *mut c_void) -> i32,
}

#[repr(C)]
struct IShellItem {
    vtbl: *const IShellItemVtbl,
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHAssocEnumHandlers(
        psz_extra: *const u16,
        af_filter: i32,
        pp_enum_handler: *mut *mut IEnumAssocHandlers,
    ) -> i32;
    fn SHCreateItemFromParsingName(
        psz_path: *const u16,
        pbc: *mut c_void,
        riid: *const Guid,
        ppv: *mut *mut c_void,
    ) -> i32;
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: u32) -> i32;
    fn CoUninitialize();
    fn CoTaskMemFree(pv: *mut c_void);
}

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn enter() -> Self {
        let hr = unsafe { CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED) };
        Self {
            should_uninit: hr >= 0 && hr != RPC_E_CHANGED_MODE,
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

unsafe fn release_unknown(ptr: *mut c_void) {
    if !ptr.is_null() {
        let vtbl = unsafe { *(ptr as *const *const IUnknownVtbl) };
        unsafe { ((*vtbl).release)(ptr) };
    }
}

unsafe fn take_co_string(ptr: *mut u16) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let mut len = 0_usize;
    while unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    let text = String::from_utf16_lossy(slice).trim().to_owned();
    unsafe { CoTaskMemFree(ptr.cast()) };
    (!text.is_empty()).then_some(text)
}

fn to_wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

fn path_to_wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn normalized_extension(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.trim();
    if ext.is_empty() {
        return None;
    }
    Some(format!(".{}", ext.to_ascii_lowercase()))
}

fn cache() -> &'static Mutex<HashMap<String, Vec<AppEntry>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Vec<AppEntry>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

// Verilen uzantı için Windows Shell'in önerdiği "Birlikte aç" uygulamalarını döndürür (bellek önbellekli).
pub fn list_for_path(path: &Path) -> Vec<AppEntry> {
    let Some(ext) = normalized_extension(path) else {
        return Vec::new();
    };
    if let Ok(guard) = cache().lock()
        && let Some(cached) = guard.get(&ext)
    {
        return cached.clone();
    }
    let mut entries = enumerate_handlers(&ext, ASSOC_FILTER_RECOMMENDED);
    if entries.is_empty() {
        entries = enumerate_handlers(&ext, ASSOC_FILTER_NONE);
    }
    if let Ok(mut guard) = cache().lock() {
        guard.insert(ext, entries.clone());
    }
    entries
}

fn enumerate_handlers(ext: &str, filter: i32) -> Vec<AppEntry> {
    let _com = ComGuard::enter();
    let wide_ext = to_wide(ext);
    let mut enum_ptr: *mut IEnumAssocHandlers = null_mut();
    let hr = unsafe { SHAssocEnumHandlers(wide_ext.as_ptr(), filter, &mut enum_ptr) };
    if hr < 0 || enum_ptr.is_null() {
        return Vec::new();
    }

    let mut result = Vec::new();
    let mut seen_ui = HashSet::new();
    loop {
        let mut handler_ptr: *mut IAssocHandler = null_mut();
        let mut fetched = 0_u32;
        let next_hr = unsafe {
            let vtbl = (*enum_ptr).vtbl;
            ((*vtbl).next)(enum_ptr, 1, &mut handler_ptr, &mut fetched)
        };
        if next_hr != S_OK || fetched == 0 || handler_ptr.is_null() {
            break;
        }
        let mut raw_ui: *mut u16 = null_mut();
        let mut raw_name: *mut u16 = null_mut();
        unsafe {
            let vtbl = (*handler_ptr).vtbl;
            let _ = ((*vtbl).get_ui_name)(handler_ptr, &mut raw_ui);
            let _ = ((*vtbl).get_name)(handler_ptr, &mut raw_name);
            release_unknown(handler_ptr.cast());
        }
        let ui_name = unsafe { take_co_string(raw_ui) };
        let handler_name = unsafe { take_co_string(raw_name) };
        if let (Some(ui_name), Some(handler_name)) = (ui_name, handler_name) {
            let dedup_key = ui_name.to_lowercase();
            if seen_ui.insert(dedup_key) {
                result.push(AppEntry { ui_name, handler_name });
                if result.len() >= 15 {
                    break;
                }
            }
        }
    }
    unsafe { release_unknown(enum_ptr.cast()) };
    result
}

// Seçilen Windows Shell IAssocHandler ile dosyayı (Store/UWP ve Win32 uygulamaları dahil) açar.
pub fn invoke_handler(path: &Path, handler_name: &str) -> Result<(), String> {
    let Some(ext) = normalized_extension(path) else {
        return Err("Dosya uzantısı bulunamadı.".to_owned());
    };
    let _com = ComGuard::enter();

    let wide_path = path_to_wide(path);
    let mut item_raw: *mut c_void = null_mut();
    let hr = unsafe {
        SHCreateItemFromParsingName(wide_path.as_ptr(), null_mut(), &IID_ISHELL_ITEM, &mut item_raw)
    };
    if hr < 0 || item_raw.is_null() {
        return Err(format!("Dosya nesnesi oluşturulamadı (0x{:08X}).", hr as u32));
    }
    let item = item_raw as *mut IShellItem;
    let mut data_obj: *mut c_void = null_mut();
    let bind_hr = unsafe {
        let vtbl = (*item).vtbl;
        ((*vtbl).bind_to_handler)(item, null_mut(), &BHID_DATA_OBJECT, &IID_IDATA_OBJECT, &mut data_obj)
    };
    unsafe { release_unknown(item_raw) };
    if bind_hr < 0 || data_obj.is_null() {
        return Err(format!("Dosya verisi bağlanamadı (0x{:08X}).", bind_hr as u32));
    }

    let mut invoked = Err("Seçilen uygulama bulunamadı.".to_owned());
    let wide_ext = to_wide(&ext);
    for filter in [ASSOC_FILTER_RECOMMENDED, ASSOC_FILTER_NONE] {
        let mut enum_ptr: *mut IEnumAssocHandlers = null_mut();
        let enum_hr = unsafe { SHAssocEnumHandlers(wide_ext.as_ptr(), filter, &mut enum_ptr) };
        if enum_hr < 0 || enum_ptr.is_null() {
            continue;
        }
        let mut found = false;
        loop {
            let mut handler_ptr: *mut IAssocHandler = null_mut();
            let mut fetched = 0_u32;
            let next_hr = unsafe {
                let vtbl = (*enum_ptr).vtbl;
                ((*vtbl).next)(enum_ptr, 1, &mut handler_ptr, &mut fetched)
            };
            if next_hr != S_OK || fetched == 0 || handler_ptr.is_null() {
                break;
            }
            let mut raw_name: *mut u16 = null_mut();
            unsafe {
                let vtbl = (*handler_ptr).vtbl;
                let _ = ((*vtbl).get_name)(handler_ptr, &mut raw_name);
            }
            let current_name = unsafe { take_co_string(raw_name) };
            if current_name.as_deref() == Some(handler_name) {
                let invoke_hr = unsafe {
                    let vtbl = (*handler_ptr).vtbl;
                    ((*vtbl).invoke)(handler_ptr, data_obj)
                };
                invoked = if invoke_hr >= 0 {
                    Ok(())
                } else {
                    Err(format!("Uygulama başlatılamadı (0x{:08X}).", invoke_hr as u32))
                };
                found = true;
            }
            unsafe { release_unknown(handler_ptr.cast()) };
            if found {
                break;
            }
        }
        unsafe { release_unknown(enum_ptr.cast()) };
        if found {
            break;
        }
    }
    unsafe { release_unknown(data_obj) };
    invoked
}

// Windows'un standart "Başka bir uygulama seç" (OpenAs_RunDLL) penceresini açar.
pub fn open_with_dialog(path: &Path) -> Result<(), String> {
    let target = path.to_string_lossy().into_owned();
    ProcessCommand::new("rundll32.exe")
        .args(["shell32.dll,OpenAs_RunDLL", &target])
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_extension_and_shell_handlers_work_for_common_types() {
        assert_eq!(normalized_extension(Path::new("photo.PNG")), Some(".png".to_owned()));
        assert_eq!(normalized_extension(Path::new("index.HTML")), Some(".html".to_owned()));
        assert_eq!(normalized_extension(Path::new("README")), None);

        // Windows sisteminde en azından .txt veya .html için önerilen uygulama listesi dönmelidir.
        let txt_apps = list_for_path(Path::new("sample.txt"));
        assert!(!txt_apps.is_empty(), ".txt için en az bir Birlikte aç uygulaması bekleniyordu");
        for app in &txt_apps {
            assert!(!app.ui_name.is_empty());
            assert!(!app.handler_name.is_empty());
        }
    }
}
