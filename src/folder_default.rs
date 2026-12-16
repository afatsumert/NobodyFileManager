use std::{env, ffi::{OsStr, OsString}, io, os::windows::ffi::OsStrExt, path::Path, ptr::{null, null_mut}};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, WIN32_ERROR},
    Storage::FileSystem::DELETE,
    System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SAM_FLAGS,
        REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW,
        RegQueryValueExW, RegSetValueExW,
    },
    UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify},
};

const DIRECTORY_SHELL: &str = r"Software\Classes\Directory\shell";
const VERB: &str = "NobodyFileManager.Open";
const BACKUP: &str = "PreviousDefault";
pub const RESTORE_ON_UNINSTALL: &str = "--restore-folder-default";

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

fn check(code: WIN32_ERROR) -> io::Result<()> {
    if code == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(code as i32)) }
}

fn absent(code: WIN32_ERROR) -> bool {
    matches!(code, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
}

#[derive(PartialEq, Eq)]
struct Value {
    kind: u32,
    data: Vec<u8>,
}

impl Value {
    fn text(value: impl AsRef<OsStr>) -> Self {
        Self {
            kind: REG_SZ,
            data: wide(value).into_iter().flat_map(u16::to_le_bytes).collect(),
        }
    }
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    fn open(root: HKEY, path: &str, access: REG_SAM_FLAGS) -> io::Result<Option<Self>> {
        let mut handle = null_mut();
        let code = unsafe { RegOpenKeyExW(root, wide(path).as_ptr(), 0, access, &mut handle) };
        if absent(code) {
            return Ok(None);
        }
        check(code)?;
        Ok(Some(Self(handle)))
    }

    fn create(root: HKEY, path: &str) -> io::Result<Self> {
        let mut handle = null_mut();
        check(unsafe {
            RegCreateKeyExW(root, wide(path).as_ptr(), 0, null(), REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_WRITE | DELETE, null(), &mut handle, null_mut())
        })?;
        Ok(Self(handle))
    }

    fn value(&self, name: &str) -> io::Result<Option<Value>> {
        let name = wide(name);
        let mut kind = 0;
        let mut length = 0;
        let code = unsafe {
            RegQueryValueExW(self.0, name.as_ptr(), null(), &mut kind, null_mut(), &mut length)
        };
        if absent(code) {
            return Ok(None);
        }
        check(code)?;
        let mut data = vec![0; length as usize];
        if length != 0 {
            check(unsafe {
                RegQueryValueExW(self.0, name.as_ptr(), null(), &mut kind, data.as_mut_ptr(), &mut length)
            })?;
            data.truncate(length as usize);
        }
        Ok(Some(Value { kind, data }))
    }

    fn set(&self, name: &str, value: &Value) -> io::Result<()> {
        check(unsafe {
            RegSetValueExW(self.0, wide(name).as_ptr(), 0, value.kind, value.data.as_ptr(), value.data.len() as u32)
        })
    }

    fn clear(&self, name: &str) -> io::Result<()> {
        let code = unsafe { RegDeleteValueW(self.0, wide(name).as_ptr()) };
        if absent(code) { Ok(()) } else { check(code) }
    }

    fn delete_tree(root: HKEY, path: &str) -> io::Result<()> {
        let code = unsafe { RegDeleteTreeW(root, wide(path).as_ptr()) };
        if absent(code) { Ok(()) } else { check(code) }
    }
}

fn command(executable: &Path) -> Value {
    let mut line = OsString::from("\"");
    line.push(executable.as_os_str());
    line.push("\" \"%1\"");
    Value::text(line)
}

fn active(shell: &Key) -> io::Result<bool> {
    Ok(shell.value("")?.is_some_and(|value| value == Value::text(VERB)))
}

pub fn enabled() -> io::Result<bool> {
    let Some(shell) = Key::open(HKEY_CURRENT_USER, DIRECTORY_SHELL, KEY_READ)? else {
        return Ok(false);
    };
    active(&shell)
}

fn enable(shell: &Key, executable: &Path) -> io::Result<()> {
    let verb = Key::create(shell.0, VERB)?;
    let launch = Key::create(verb.0, "command")?;
    verb.set("MUIVerb", &Value::text("NobodyFileManager"))?;
    launch.set("", &command(executable))?;
    if !active(shell)? {
        match shell.value("")? {
            Some(previous) => verb.set(BACKUP, &previous)?,
            None => verb.clear(BACKUP)?,
        }
        shell.set("", &Value::text(VERB))?;
    }
    Ok(())
}

fn disable(shell: &Key, executable: Option<&Path>) -> io::Result<()> {
    let Some(verb) = Key::open(shell.0, VERB, KEY_READ)? else {
        return Ok(());
    };
    if let Some(executable) = executable {
        let Some(launch) = Key::open(verb.0, "command", KEY_READ)? else {
            return Ok(());
        };
        if launch.value("")? != Some(command(executable)) {
            return Ok(());
        }
    }
    if active(shell)? {
        match verb.value(BACKUP)? {
            Some(previous) => shell.set("", &previous)?,
            None => shell.clear("")?,
        }
    }
    drop(verb);
    Key::delete_tree(shell.0, VERB)
}

fn notify_shell() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, null(), null()) };
}

pub fn set_enabled(on: bool) -> io::Result<()> {
    if on {
        let executable = env::current_exe()?;
        let shell = Key::create(HKEY_CURRENT_USER, DIRECTORY_SHELL)?;
        enable(&shell, &executable)?;
    } else if let Some(shell) = Key::open(HKEY_CURRENT_USER, DIRECTORY_SHELL, KEY_READ | KEY_WRITE | DELETE)? {
        disable(&shell, None)?;
    }
    notify_shell();
    Ok(())
}

pub fn uninstall() -> io::Result<()> {
    let executable = env::current_exe()?;
    if let Some(shell) = Key::open(HKEY_CURRENT_USER, DIRECTORY_SHELL, KEY_READ | KEY_WRITE | DELETE)? {
        disable(&shell, Some(&executable))?;
        notify_shell();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_command_quotes_the_executable_and_target() {
        let executable = Path::new(r"C:\Program Files\NobodyFileManager\nfm.exe");
        let expected = r#""C:\Program Files\NobodyFileManager\nfm.exe" "%1""#;
        assert!(command(executable) == Value::text(expected));
    }

    #[test]
    #[ignore = "requires write access to the current user's Windows registry"]
    fn folder_default_preserves_previous_values_and_external_changes() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = format!(r"Software\NobodyFileManager\Tests\{}", directory.path().file_name().unwrap().to_string_lossy());
        let shell = Key::create(HKEY_CURRENT_USER, &path)?;
        let executable = directory.path().join("Nobody File Manager.exe");
        let different = directory.path().join("other.exe");

        let result = (|| {
            enable(&shell, &executable)?;
            assert!(active(&shell)?);
            disable(&shell, Some(&different))?;
            assert!(active(&shell)?);
            disable(&shell, Some(&executable))?;
            assert!(shell.value("")?.is_none());

            let original = Value::text("open");
            shell.set("", &original)?;
            enable(&shell, &executable)?;
            enable(&shell, &executable)?;
            disable(&shell, None)?;
            assert!(shell.value("")? == Some(original));

            enable(&shell, &executable)?;
            let external = Value::text("another-app");
            shell.set("", &external)?;
            disable(&shell, None)?;
            assert!(shell.value("")? == Some(external));
            Ok(())
        })();
        drop(shell);
        Key::delete_tree(HKEY_CURRENT_USER, &path)?;
        result
    }
}
