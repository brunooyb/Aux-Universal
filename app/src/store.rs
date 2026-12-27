//! What the app keeps between runs: a few settings under HKCU\Software\AuxUniversal and the
//! Start-with-Windows entry. The only other file it writes is the crash log.

use windows::core::HSTRING;
use windows::Win32::System::Registry::*;

const KEY: &str = r"Software\AuxUniversal";

/// Debug builds only: AUX_PROFILE=<name> gives a copy its own registry key, data folder,
/// Startup entry and single-instance lock, so it runs as a new user beside the usual copy. "" otherwise.
pub fn profile_suffix() -> String {
    if !cfg!(debug_assertions) {
        return String::new();
    }
    match std::env::var("AUX_PROFILE") {
        Ok(p) if !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric()) => format!("-{p}"),
        _ => String::new(),
    }
}

fn reg_key() -> HSTRING {
    HSTRING::from(format!("{KEY}{}", profile_suffix()))
}

fn run_name() -> HSTRING {
    HSTRING::from(format!("AuxUniversal{}", profile_suffix()))
}
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

pub fn get_u32(name: &str, default: u32) -> u32 {
    let mut v = 0u32;
    let mut len = 4u32;
    let ok = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, &reg_key(), &HSTRING::from(name), RRF_RT_REG_DWORD, None,
            Some(&mut v as *mut u32 as *mut _), Some(&mut len))
        .is_ok()
    };
    if ok { v } else { default }
}

pub fn set_u32(name: &str, v: u32) {
    unsafe {
        let mut key = HKEY::default();
        if RegCreateKeyExW(HKEY_CURRENT_USER, &reg_key(), None, None, REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None,
            &mut key, None).is_ok()
        {
            let bytes = v.to_le_bytes();
            let _ = RegSetValueExW(key, &HSTRING::from(name), None, REG_DWORD, Some(&bytes));
            let _ = RegCloseKey(key);
        }
    }
}

/// HKCU DWORD outside the app's key (Windows' theme settings).
pub fn system_u32(path: &str, name: &str) -> Option<u32> {
    let mut v = 0u32;
    let mut len = 4u32;
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(path), &HSTRING::from(name), RRF_RT_REG_DWORD, None,
            Some(&mut v as *mut u32 as *mut _), Some(&mut len))
        .is_ok()
        .then_some(v)
    }
}

/// Whether Windows shows a light taskbar.
pub fn taskbar_light() -> bool {
    system_u32(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "SystemUsesLightTheme").unwrap_or(0) != 0
}

/// Whether Windows' transparency effects are on (Settings, Accessibility, Visual effects).
pub fn transparency_on() -> bool {
    system_u32(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "EnableTransparency").unwrap_or(1) != 0
}

/// The theme chosen in Settings: 0 as Windows' taskbar, 1 light, 2 dark, 3 black.
pub fn theme() -> u8 {
    get_u32("Theme", 0).min(3) as u8
}

/// Whether that choice means dark now.
pub fn dark(theme: u8) -> bool {
    match theme {
        1 => false,
        2 | 3 => true,
        _ => !taskbar_light(),
    }
}

fn exe_command() -> String {
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    format!("\"{exe}\"")
}

pub fn starts_with_windows() -> bool {
    let mut buf = [0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    let ok = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(RUN), &run_name(), RRF_RT_REG_SZ, None,
            Some(buf.as_mut_ptr() as *mut _), Some(&mut len))
        .is_ok()
    };
    ok && String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)]).eq_ignore_ascii_case(&exe_command())
}

pub fn set_start_with_windows(on: bool) {
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(RUN), None, KEY_SET_VALUE, &mut key).is_err() {
            return;
        }
        if on {
            let v: Vec<u16> = exe_command().encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2);
            let _ = RegSetValueExW(key, &run_name(), None, REG_SZ, Some(bytes));
        } else {
            let _ = RegDeleteValueW(key, &run_name());
        }
        let _ = RegCloseKey(key);
    }
}

/// %LOCALAPPDATA%\AuxUniversal, for the crash log.
pub fn data_dir() -> std::path::PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join(format!("AuxUniversal{}", profile_suffix()))
}
