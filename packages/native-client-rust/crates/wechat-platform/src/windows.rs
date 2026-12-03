use super::*;
use std::{
    ffi::c_void,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle},
    },
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
    System::Threading::*,
};
fn wide(path: &Path) -> io::Result<Vec<u16>> {
    let path = std::path::absolute(path)?;
    let units: Vec<u16> = path.as_os_str().encode_wide().collect();
    if units.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path contains a NUL",
        ));
    }
    let mut result: Vec<u16> = if units.starts_with(&[92, 92, 63, 92]) {
        units
    } else if units.starts_with(&[92, 92]) {
        "\\\\?\\UNC\\"
            .encode_utf16()
            .chain(units[2..].iter().copied())
            .collect()
    } else {
        "\\\\?\\".encode_utf16().chain(units).collect()
    };
    result.push(0);
    Ok(result)
}
struct Local(*mut c_void);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}
struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                CloseHandle(self.0);
            }
        }
    }
}
fn error() -> io::Error {
    io::Error::last_os_error()
}
fn sid_string(sid: PSID) -> io::Result<String> {
    let mut text = std::ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(error());
    }
    let _memory = Local(text.cast());
    let mut n = 0;
    unsafe {
        while *text.add(n) != 0 {
            n += 1;
        }
    }
    Ok(String::from_utf16_lossy(unsafe {
        std::slice::from_raw_parts(text, n)
    }))
}
const SYSTEM_SID: &str = "S-1-5-18";
const BUILTIN_ADMINISTRATORS_SID: &str = "S-1-5-32-544";

static TOKEN_HAS_ADMINISTRATORS_GROUP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
static DEFAULT_OWNER_SET: std::sync::OnceLock<()> = std::sync::OnceLock::new();

fn current_process_token(access: u32) -> io::Result<Handle> {
    let mut token = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut token) } == 0 {
        return Err(error());
    }
    Ok(Handle(token))
}
fn token_information(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> io::Result<Vec<usize>> {
    let mut bytes = 0;
    unsafe {
        GetTokenInformation(token, class, std::ptr::null_mut(), 0, &mut bytes);
    }
    if bytes == 0 {
        return Err(error());
    }
    let mut storage = vec![0usize; (bytes as usize).div_ceil(std::mem::size_of::<usize>())];
    if unsafe { GetTokenInformation(token, class, storage.as_mut_ptr().cast(), bytes, &mut bytes) }
        == 0
    {
        return Err(error());
    }
    Ok(storage)
}
pub fn user_sid_string() -> io::Result<String> {
    let token = current_process_token(TOKEN_QUERY)?;
    let storage = token_information(token.0, TokenUser)?;
    sid_string(unsafe { (*(storage.as_ptr() as *const TOKEN_USER)).User.Sid })
}
pub fn is_elevated() -> io::Result<bool> {
    let token = current_process_token(TOKEN_QUERY)?;
    let storage = token_information(token.0, TokenElevation)?;
    if storage.len() * std::mem::size_of::<usize>() < std::mem::size_of::<TOKEN_ELEVATION>() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "truncated TOKEN_ELEVATION buffer",
        ));
    }
    let elevation = unsafe { &*(storage.as_ptr() as *const TOKEN_ELEVATION) };
    Ok(elevation.TokenIsElevated != 0)
}
fn query_token_has_administrators_group() -> io::Result<bool> {
    let token = current_process_token(TOKEN_QUERY)?;
    let storage = token_information(token.0, TokenGroups)?;
    let total_bytes = storage.len() * std::mem::size_of::<usize>();
    let header_bytes = std::mem::offset_of!(TOKEN_GROUPS, Groups);
    if total_bytes < header_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "truncated TOKEN_GROUPS buffer",
        ));
    }
    let groups = storage.as_ptr() as *const TOKEN_GROUPS;
    let count = unsafe { (*groups).GroupCount as usize };
    let needed = count
        .checked_mul(std::mem::size_of::<SID_AND_ATTRIBUTES>())
        .and_then(|size| header_bytes.checked_add(size))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid TOKEN_GROUPS count"))?;
    if needed > total_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "truncated TOKEN_GROUPS buffer",
        ));
    }
    let first = unsafe { std::ptr::addr_of!((*groups).Groups).cast::<SID_AND_ATTRIBUTES>() };
    for i in 0..count {
        let entry = unsafe { &*first.add(i) };
        if !entry.Sid.is_null() && sid_string(entry.Sid)? == BUILTIN_ADMINISTRATORS_SID {
            return Ok(true);
        }
    }
    Ok(false)
}
fn token_has_administrators_group() -> io::Result<bool> {
    if let Some(&has_admin) = TOKEN_HAS_ADMINISTRATORS_GROUP.get() {
        return Ok(has_admin);
    }
    let has_admin = query_token_has_administrators_group()?;
    let _ = TOKEN_HAS_ADMINISTRATORS_GROUP.set(has_admin);
    Ok(has_admin)
}
pub fn use_current_user_default_owner() -> io::Result<()> {
    if DEFAULT_OWNER_SET.get().is_some() {
        return Ok(());
    }
    let query = current_process_token(TOKEN_QUERY)?;
    let user_storage = token_information(query.0, TokenUser)?;
    let user_sid = unsafe { (*(user_storage.as_ptr() as *const TOKEN_USER)).User.Sid };
    let owner_storage = token_information(query.0, TokenOwner)?;
    let owner_sid = unsafe { (*(owner_storage.as_ptr() as *const TOKEN_OWNER)).Owner };
    if !owner_sid.is_null() && unsafe { EqualSid(owner_sid, user_sid) } != 0 {
        let _ = DEFAULT_OWNER_SET.set(());
        return Ok(());
    }
    let adjust = current_process_token(TOKEN_ADJUST_DEFAULT)?;
    let desired = TOKEN_OWNER { Owner: user_sid };
    if unsafe {
        SetTokenInformation(
            adjust.0,
            TokenOwner,
            (&desired as *const TOKEN_OWNER).cast(),
            std::mem::size_of::<TOKEN_OWNER>() as u32,
        )
    } == 0
    {
        return Err(error());
    }
    let _ = DEFAULT_OWNER_SET.set(());
    Ok(())
}
fn descriptor() -> io::Result<Local> {
    let sid = user_sid_string()?;
    let text: Vec<u16> = format!("O:{sid}D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;{sid})")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut descriptor = std::ptr::null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(error());
    }
    Ok(Local(descriptor))
}
fn attributes(descriptor: &Local) -> SECURITY_ATTRIBUTES {
    SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    }
}
fn no_reparse(file: &File) -> io::Result<()> {
    if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "reparse points are unsupported",
        ));
    }
    Ok(())
}
pub fn open(options: &super::OpenOptions, path: &Path) -> io::Result<File> {
    let descriptor = descriptor()?;
    let attributes = attributes(&descriptor);
    if !(options.read || options.write || options.append) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "read or write access is required",
        ));
    }
    let access = READ_CONTROL
        | if options.read { GENERIC_READ } else { 0 }
        | if options.write {
            GENERIC_WRITE
        } else if options.append {
            FILE_APPEND_DATA
        } else {
            0
        };
    let disposition = if options.create_new {
        CREATE_NEW
    } else if options.create && options.truncate {
        CREATE_ALWAYS
    } else if options.create {
        OPEN_ALWAYS
    } else if options.truncate {
        TRUNCATE_EXISTING
    } else {
        OPEN_EXISTING
    };
    let handle = unsafe {
        CreateFileW(
            wide(path)?.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            &attributes,
            disposition,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(error());
    }
    let file = unsafe { File::from_raw_handle(handle) };
    no_reparse(&file)?;
    if options.private && !private_file(&file, &file.metadata()?)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "file must have an owner-only ACL",
        ));
    }
    Ok(file)
}
fn path_handle_with_access(path: &Path, access: u32) -> io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options
        .access_mode(access)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    let file = options.open(path)?;
    no_reparse(&file)?;
    Ok(file)
}
fn path_handle(path: &Path, write_acl: bool) -> io::Result<File> {
    path_handle_with_access(path, READ_CONTROL | if write_acl { WRITE_DAC } else { 0 })
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnerKind {
    CurrentUser,
    BuiltinAdministrators,
    Other,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileSecurity {
    owner: OwnerKind,
    dacl_private: bool,
    dacl_allows_current_user_only: bool,
}
fn inspect_security(file: &File) -> io::Result<FileSecurity> {
    no_reparse(file)?;
    let mut owner = std::ptr::null_mut();
    let mut acl = std::ptr::null_mut();
    let mut sd = std::ptr::null_mut();
    let result = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            &mut acl,
            std::ptr::null_mut(),
            &mut sd,
        )
    };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    let _memory = Local(sd);
    let current = user_sid_string()?;
    let owner_kind = if owner.is_null() {
        OwnerKind::Other
    } else {
        match sid_string(owner)?.as_str() {
            sid if sid == current => OwnerKind::CurrentUser,
            BUILTIN_ADMINISTRATORS_SID => OwnerKind::BuiltinAdministrators,
            _ => OwnerKind::Other,
        }
    };
    if acl.is_null() {
        // A null DACL grants everyone full access.
        return Ok(FileSecurity {
            owner: owner_kind,
            dacl_private: false,
            dacl_allows_current_user_only: false,
        });
    }
    let mut dacl_private = true;
    let mut has_deny = false;
    let mut current_mask = 0u32;
    for i in 0..unsafe { (*acl).AceCount } {
        let mut ace = std::ptr::null_mut();
        if unsafe { GetAce(acl, i as u32, &mut ace) } == 0 {
            return Err(error());
        }
        let header = unsafe { &*(ace as *const ACE_HEADER) };
        if header.AceType == 1 {
            has_deny = true;
            continue;
        }
        if header.AceType != 0 {
            dacl_private = false;
            break;
        }
        let allowed = unsafe { &*(ace as *const ACCESS_ALLOWED_ACE) };
        let sid = sid_string(&allowed.SidStart as *const _ as PSID)?;
        if allowed.Mask != 0 {
            if sid == current {
                if (header.AceFlags & INHERIT_ONLY_ACE as u8) == 0 {
                    current_mask |= allowed.Mask;
                }
            } else if sid != SYSTEM_SID {
                dacl_private = false;
                break;
            }
        }
    }
    let can_reclaim = (current_mask & (WRITE_OWNER | GENERIC_ALL)) != 0;
    Ok(FileSecurity {
        owner: owner_kind,
        dacl_private,
        dacl_allows_current_user_only: dacl_private && !has_deny && can_reclaim,
    })
}
fn security(file: &File, check_acl: bool) -> io::Result<bool> {
    let info = inspect_security(file)?;
    Ok(info.owner == OwnerKind::CurrentUser && (!check_acl || info.dacl_private))
}
pub fn private_file(file: &File, _metadata: &Metadata) -> io::Result<bool> {
    security(file, true)
}
pub fn private_path(path: &Path) -> io::Result<bool> {
    security(&path_handle(path, false)?, true)
}
pub fn owned_path(path: &Path) -> io::Result<bool> {
    security(&path_handle(path, false)?, false)
}
pub fn is_admin_owned_private_path(path: &Path) -> io::Result<bool> {
    if !token_has_administrators_group()? {
        return Ok(false);
    }
    let file = path_handle(path, false)?;
    let info = inspect_security(&file)?;
    Ok(info.owner == OwnerKind::BuiltinAdministrators && info.dacl_allows_current_user_only)
}
pub fn reclaim_admin_owned_private_file(path: &Path) -> io::Result<bool> {
    if !token_has_administrators_group()? {
        return Ok(false);
    }
    let readonly = path_handle(path, false)?;
    if !readonly.metadata()?.is_file() {
        return Ok(false);
    }
    let info = inspect_security(&readonly)?;
    if !(info.owner == OwnerKind::BuiltinAdministrators && info.dacl_allows_current_user_only) {
        return Ok(false);
    }
    drop(readonly);
    let writable = path_handle_with_access(path, READ_CONTROL | WRITE_OWNER)?;
    if !writable.metadata()?.is_file() {
        return Ok(false);
    }
    let fresh = inspect_security(&writable)?;
    if !(fresh.owner == OwnerKind::BuiltinAdministrators && fresh.dacl_allows_current_user_only) {
        return Ok(false);
    }
    let token = current_process_token(TOKEN_QUERY)?;
    let user_storage = token_information(token.0, TokenUser)?;
    let user_sid = unsafe { (*(user_storage.as_ptr() as *const TOKEN_USER)).User.Sid };
    let result = unsafe {
        SetSecurityInfo(
            writable.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            user_sid,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    if !private_file(&writable, &writable.metadata()?)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "file is not private after restoring owner",
        ));
    }
    Ok(true)
}
fn protect_with_handle(file: &File, writable: HANDLE) -> io::Result<()> {
    if !security(file, false)? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "file is not owned by this user",
        ));
    }
    let descriptor = descriptor()?;
    let mut present = 0;
    let mut defaulted = 0;
    let mut acl = std::ptr::null_mut();
    if unsafe { GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut acl, &mut defaulted) }
        == 0
        || present == 0
    {
        return Err(error());
    }
    let result = unsafe {
        SetSecurityInfo(
            writable,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            acl,
            std::ptr::null_mut(),
        )
    };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    Ok(())
}
pub fn protect(file: &File) -> io::Result<()> {
    let writable = Handle(unsafe {
        ReOpenFile(
            file.as_raw_handle(),
            READ_CONTROL | WRITE_DAC,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_FLAG_BACKUP_SEMANTICS,
        )
    });
    if writable.0 == INVALID_HANDLE_VALUE {
        return Err(error());
    }
    protect_with_handle(file, writable.0)
}
pub fn protect_path(path: &Path) -> io::Result<()> {
    // This handle already grants WRITE_DAC. Reopening a directory is unnecessary
    // and can fail even when the owner can update its security descriptor.
    let file = path_handle(path, true)?;
    protect_with_handle(&file, file.as_raw_handle())
}
pub fn create_dir(path: &Path) -> io::Result<()> {
    if path.exists() {
        no_reparse(&path_handle(path, false)?)?;
        return Ok(());
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        create_dir(parent)?;
    }
    match create_dir_new(path) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        result => result,
    }
}
pub fn create_dir_new(path: &Path) -> io::Result<()> {
    let descriptor = descriptor()?;
    let attributes = attributes(&descriptor);
    if unsafe { CreateDirectoryW(wide(path)?.as_ptr(), &attributes) } == 0 {
        return Err(error());
    }
    Ok(())
}
pub fn process_identity(pid: u32) -> Option<(String, std::path::PathBuf)> {
    let handle = Handle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) });
    if handle.0.is_null() {
        return None;
    }
    let mut exit = 0;
    if unsafe { GetExitCodeProcess(handle.0, &mut exit) } == 0 || exit != 259 {
        return None;
    }
    let mut created: FILETIME = unsafe { std::mem::zeroed() };
    let mut exited = created;
    let mut kernel = created;
    let mut user = created;
    if unsafe { GetProcessTimes(handle.0, &mut created, &mut exited, &mut kernel, &mut user) } == 0
    {
        return None;
    }
    let mut path = vec![0u16; 32768];
    let mut len = path.len() as u32;
    if unsafe { QueryFullProcessImageNameW(handle.0, 0, path.as_mut_ptr(), &mut len) } == 0 {
        return None;
    }
    let executable = std::fs::canonicalize(String::from_utf16(&path[..len as usize]).ok()?).ok()?;
    Some((
        format!("{}:{}", created.dwHighDateTime, created.dwLowDateTime),
        executable,
    ))
}
pub fn publish_directory(source: &Path, destination: &Path) -> io::Result<()> {
    if unsafe {
        MoveFileExW(
            wide(source)?.as_ptr(),
            wide(destination)?.as_ptr(),
            MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(error());
    }
    Ok(())
}
pub fn same_path_file(path: &Path, file: &File) -> io::Result<bool> {
    fn identity(file: &File) -> io::Result<(u32, u32, u32)> {
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(error());
        }
        Ok((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    }
    Ok(identity(&path_handle(path, false)?)? == identity(file)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_paths_are_lossless_extended_and_reject_embedded_nuls() {
        use std::os::windows::ffi::OsStringExt;
        let path =
            std::path::PathBuf::from(std::ffi::OsString::from_wide(&[67, 58, 92, 97, 0, 98]));
        assert_eq!(wide(&path).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(
            String::from_utf16_lossy(&wide(Path::new("C:\\a b")).unwrap()),
            "\\\\?\\C:\\a b\0"
        );
    }
    #[test]
    fn junctions_are_rejected_before_private_directory_admission() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        crate::private_dir(&target).unwrap();
        let link = root.path().join("junction");
        let result = Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output()
            .unwrap();
        assert!(result.status.success(), "junction fixture creation failed");
        assert!(crate::is_link(&std::fs::symlink_metadata(&link).unwrap()));
        assert!(crate::private_dir(&link).is_err());
        assert!(crate::OpenOptions::new().read(true).open(&link).is_err());
        std::fs::remove_dir(&link).unwrap();
    }
    #[test]
    fn an_everyone_acl_is_rejected_and_owner_can_restore_private_access() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("private-key");
        let file = crate::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        assert!(crate::private_file(&file).unwrap());
        let text: Vec<u16> = "D:P(A;;FA;;;WD)".encode_utf16().chain(Some(0)).collect();
        let mut sd = std::ptr::null_mut();
        assert_ne!(
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    text.as_ptr(),
                    1,
                    &mut sd,
                    std::ptr::null_mut(),
                )
            },
            0
        );
        let _memory = Local(sd);
        let mut present = 0;
        let mut defaulted = 0;
        let mut acl = std::ptr::null_mut();
        assert_ne!(
            unsafe { GetSecurityDescriptorDacl(sd, &mut present, &mut acl, &mut defaulted) },
            0
        );
        let writable = path_handle(&path, true).unwrap();
        assert_eq!(
            unsafe {
                SetSecurityInfo(
                    writable.as_raw_handle(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    acl,
                    std::ptr::null_mut(),
                )
            },
            0
        );
        assert!(!crate::private_file(&file).unwrap());
        crate::protect_path(&path, false).unwrap();
        assert!(crate::private_file(&file).unwrap());
    }
    #[test]
    fn an_owned_directory_acl_can_be_protected_repeatedly() {
        let root = crate::private_tempdir("directory-acl-").unwrap();
        assert!(crate::owned_path(root.path()).unwrap());
        for _ in 0..2 {
            crate::protect_path(root.path(), true).unwrap();
            assert!(crate::private_path(root.path()).unwrap());
        }
    }
    #[test]
    fn default_owner_keeps_raw_created_files_owned_by_current_user() {
        crate::use_current_user_default_owner().unwrap();
        let root = crate::private_tempdir("default-owner-").unwrap();
        let path = root.path().join("companion.sqlite-wal");
        std::fs::write(&path, b"wal-bytes").unwrap();
        assert!(crate::private_path(&path).unwrap());
        assert!(!crate::is_admin_owned_private_path(&path).unwrap());
        assert!(!crate::reclaim_admin_owned_private_file(&path).unwrap());
    }
    #[test]
    #[expect(clippy::too_many_lines)]
    fn admin_owned_private_file_is_detected_and_reclaimed_only_for_user_private_acls() {
        if !crate::is_elevated().unwrap() {
            return;
        }
        let root = crate::private_tempdir("admin-owner-").unwrap();
        let path = root.path().join("sidecar.sqlite-shm");
        let file = crate::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        drop(file);

        let admin_text: Vec<u16> = BUILTIN_ADMINISTRATORS_SID
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut admin_sid = std::ptr::null_mut();
        assert_ne!(
            unsafe { ConvertStringSidToSidW(admin_text.as_ptr(), &mut admin_sid) },
            0
        );
        let _admin_mem = Local(admin_sid);

        let set_owner_admin = |target: &Path| {
            let handle = path_handle_with_access(target, READ_CONTROL | WRITE_OWNER).unwrap();
            assert_eq!(
                unsafe {
                    SetSecurityInfo(
                        handle.as_raw_handle(),
                        SE_FILE_OBJECT,
                        OWNER_SECURITY_INFORMATION,
                        admin_sid,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    )
                },
                0
            );
        };
        let set_dacl = |target: &Path, sddl: &str| {
            let text: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
            let mut sd = std::ptr::null_mut();
            assert_ne!(
                unsafe {
                    ConvertStringSecurityDescriptorToSecurityDescriptorW(
                        text.as_ptr(),
                        1,
                        &mut sd,
                        std::ptr::null_mut(),
                    )
                },
                0
            );
            let _sd_mem = Local(sd);
            let mut present = 0;
            let mut defaulted = 0;
            let mut acl = std::ptr::null_mut();
            assert_ne!(
                unsafe { GetSecurityDescriptorDacl(sd, &mut present, &mut acl, &mut defaulted) },
                0
            );
            let mut opts = std::fs::OpenOptions::new();
            opts.access_mode(READ_CONTROL | WRITE_DAC)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
            let handle = opts.open(target).unwrap();
            assert_eq!(
                unsafe {
                    SetSecurityInfo(
                        handle.as_raw_handle(),
                        SE_FILE_OBJECT,
                        DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        acl,
                        std::ptr::null_mut(),
                    )
                },
                0
            );
        };

        // Private {SYSTEM, CurrentUser} DACL + BUILTIN\Administrators owner:
        // private_path stays false, detection is true, reclaim restores owner.
        set_owner_admin(&path);
        assert!(!crate::private_path(&path).unwrap());
        assert!(crate::is_admin_owned_private_path(&path).unwrap());
        assert!(crate::reclaim_admin_owned_private_file(&path).unwrap());
        assert!(crate::private_path(&path).unwrap());
        assert!(!crate::is_admin_owned_private_path(&path).unwrap());

        // Broad or non-user-specific DACLs must NOT be reclaimed.
        let sid = user_sid_string().unwrap();
        set_owner_admin(&path);
        for sddl in [
            "D:P(A;;FA;;;WD)".to_string(),
            format!("D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;{sid})"),
            format!("D:P(D;;0x2;;;{sid})(A;;FA;;;SY)(A;;FA;;;{sid})"),
            format!("D:P(A;;FA;;;SY)(A;;FR;;;{sid})"),
        ] {
            set_dacl(&path, &sddl);
            assert!(
                !crate::is_admin_owned_private_path(&path).unwrap(),
                "sddl must not match admin-owned private: {sddl}"
            );
            assert!(
                !crate::reclaim_admin_owned_private_file(&path).unwrap(),
                "sddl must not be reclaimed: {sddl}"
            );
            assert!(!crate::private_path(&path).unwrap());
        }
        // A SYSTEM-only DACL denies even reading attributes/reparse state to the user,
        // so detection, reclaim, and private_path must all refuse (Ok(false) or Err).
        let restore_handle = path_handle(&path, true).unwrap();
        set_dacl(&path, "D:P(A;;FA;;;SY)");
        assert!(!crate::is_admin_owned_private_path(&path).unwrap_or(false));
        assert!(!crate::reclaim_admin_owned_private_file(&path).unwrap_or(false));
        assert!(!crate::private_path(&path).unwrap_or(false));

        // Restore private DACL via the held WRITE_DAC handle, then restore owner
        // so tempdir cleanup succeeds cleanly.
        let restore_sddl: Vec<u16> = format!("D:P(A;;FA;;;SY)(A;;FA;;;{sid})")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut restore_sd = std::ptr::null_mut();
        assert_ne!(
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    restore_sddl.as_ptr(),
                    1,
                    &mut restore_sd,
                    std::ptr::null_mut(),
                )
            },
            0
        );
        let _restore_mem = Local(restore_sd);
        let mut present = 0;
        let mut defaulted = 0;
        let mut acl = std::ptr::null_mut();
        assert_ne!(
            unsafe {
                GetSecurityDescriptorDacl(restore_sd, &mut present, &mut acl, &mut defaulted)
            },
            0
        );
        assert_eq!(
            unsafe {
                SetSecurityInfo(
                    restore_handle.as_raw_handle(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    acl,
                    std::ptr::null_mut(),
                )
            },
            0
        );
        drop(restore_handle);
        assert!(crate::reclaim_admin_owned_private_file(&path).unwrap());
        assert!(crate::private_path(&path).unwrap());

        // Directories owned by BUILTIN\Administrators are detected read-only, but
        // reclaim_admin_owned_private_file only reclaims regular files.
        let subdir = root.path().join("admin-dir");
        crate::private_dir(&subdir).unwrap();
        set_owner_admin(&subdir);
        assert!(crate::is_admin_owned_private_path(&subdir).unwrap());
        assert!(!crate::reclaim_admin_owned_private_file(&subdir).unwrap());
        assert!(!crate::private_path(&subdir).unwrap());
    }
}
