//! Stage writes beside the destination so replacement never crosses volumes.
#[cfg(windows)]
use crate::display_path;
#[cfg(windows)]
use anyhow::{anyhow, ensure};
use anyhow::{Context, Result};
use std::{fs, io::Write, path::Path};

// Atomic saves replace the file itself. Lock a stable sibling for the full
// read-modify-write cycle, including the first launch when the file is absent.
pub(super) fn lock_for_write(path: &Path) -> Result<fs::File> {
    fs::create_dir_all(path.parent().context("Missing destination folder")?)?;
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))?;
    lock.lock()
        .context("Could not lock launcher data for saving")?;
    Ok(lock)
}

pub(super) fn stage(path: &Path) -> Result<tempfile::NamedTempFile> {
    let parent = path.parent().context("Missing destination folder")?;
    fs::create_dir_all(parent)?;
    Ok(tempfile::NamedTempFile::new_in(parent)?)
}

pub(super) fn write_file_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = stage(path)?;
    file.write_all(bytes)?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub(super) fn write_private_file_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = stage(path)?;
    set_private_file_permissions(file.path())?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(unix)]
fn set_private_file_permissions(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(windows)]
fn set_private_file_permissions(path: &Path) -> Result<()> {
    set_windows_owner_only_file_dacl(path)
}

#[cfg(all(not(unix), not(windows)))]
fn set_private_file_permissions(path: &Path) -> Result<()> {
    let _ = fs::metadata(path)?;
    Ok(())
}

#[cfg(windows)]
fn set_windows_owner_only_file_dacl(path: &Path) -> Result<()> {
    use std::{ffi::OsStr, os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::{
        Foundation::{GetLastError, LocalFree},
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            SetFileSecurityW, DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
            PSECURITY_DESCRIPTOR,
        },
    };

    let mut path_wide = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let mut sddl_wide = OsStr::new("D:P(A;;FA;;;OW)(A;;FA;;;SY)(A;;FA;;;BA)")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let mut security_descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl_wide.as_mut_ptr(),
            SDDL_REVISION_1,
            &mut security_descriptor,
            ptr::null_mut(),
        )
    };
    if converted == 0 {
        return Err(anyhow!(
            "failed to build private Windows file security descriptor: {}",
            unsafe { GetLastError() }
        ));
    }

    let result = unsafe {
        SetFileSecurityW(
            path_wide.as_mut_ptr(),
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            security_descriptor,
        )
    };
    let last_error = unsafe { GetLastError() };
    unsafe {
        LocalFree(security_descriptor);
    }
    ensure!(
        result != 0,
        "failed to apply private Windows file permissions to {}: {}",
        display_path(path),
        last_error
    );
    Ok(())
}
