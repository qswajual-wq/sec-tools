//! Check the Windows password of the current user, as the login screen does.
//! A Microsoft account takes its online password here, not the PIN.

use anyhow::{bail, Result};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCOUNT_RESTRICTION, ERROR_LOGON_FAILURE, HANDLE};
use windows_sys::Win32::Security::{LogonUserW, LOGON32_LOGON_INTERACTIVE, LOGON32_PROVIDER_DEFAULT};
use windows_sys::Win32::System::WindowsProgramming::GetUserNameW;

pub fn verify(password: &str) -> Result<bool> {
    let user = user()?;
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (name, domain, secret) = (wide(&user), wide("."), wide(password));
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: every string ends with a NUL, and the token is closed below.
    let ok = unsafe {
        LogonUserW(name.as_ptr(), domain.as_ptr(), secret.as_ptr(), LOGON32_LOGON_INTERACTIVE, LOGON32_PROVIDER_DEFAULT, &mut token)
    };
    if ok != 0 {
        // SAFETY: a token LogonUserW gave.
        unsafe { CloseHandle(token) };
        return Ok(true);
    }
    // SAFETY: no arguments.
    match unsafe { GetLastError() } {
        ERROR_LOGON_FAILURE => Ok(false),
        // An empty password is right but may not log on.
        ERROR_ACCOUNT_RESTRICTION => Ok(password.is_empty()),
        code => bail!("Windows could not check the password of {user} (error {code})"),
    }
}

fn user() -> Result<String> {
    let mut buffer = [0u16; 257];
    let mut size = buffer.len() as u32;
    // SAFETY: the size given is the size of the buffer.
    if unsafe { GetUserNameW(buffer.as_mut_ptr(), &mut size) } == 0 {
        bail!("cannot tell who is logged on");
    }
    // The size counts the NUL at the end.
    Ok(String::from_utf16_lossy(&buffer[..size.saturating_sub(1) as usize]))
}
