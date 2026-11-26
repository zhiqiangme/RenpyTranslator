use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::{CoreError, CoreResult};

/// 使用 Windows 当前用户 DPAPI 加密字符串，返回 Base64。
/// 与旧版 WPF 及游戏内 Python 模组完全兼容（CRYPTPROTECT_UI_FORBIDDEN = 0x1、空熵、空描述）。
pub fn protect(text: &str) -> CoreResult<String> {
    let encrypted = dpapi_convert(text.as_bytes(), true)?;
    Ok(STANDARD.encode(encrypted))
}

/// 解密由 protect（或旧版 WPF / PowerShell ProtectedData.CurrentUser）生成的 Base64 密文。
pub fn unprotect(encoded: &str) -> CoreResult<String> {
    let raw = STANDARD
        .decode(encoded.trim())
        .map_err(|_| CoreError::user("密钥加密/解密失败，请在原 Windows 用户下操作或重新填写密钥。"))?;
    let decrypted = dpapi_convert(&raw, false)?;
    String::from_utf8(decrypted)
        .map_err(|_| CoreError::user("密钥加密/解密失败，请在原 Windows 用户下操作或重新填写密钥。"))
}

#[cfg(windows)]
fn dpapi_convert(bytes: &[u8], encrypt: bool) -> CoreResult<Vec<u8>> {
    use std::ptr;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    // 空字节切片仍可传入安全指针（避免 null 指针引发未定义行为）
    let mut dummy = [0u8; 1];
    let data_ptr = if bytes.is_empty() {
        dummy.as_mut_ptr()
    } else {
        bytes.as_ptr() as *mut u8
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: data_ptr,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };

    let ok = unsafe {
        if encrypt {
            CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };

    if ok == 0 {
        return Err(CoreError::user(
            "密钥加密/解密失败，请在原 Windows 用户下操作或重新填写密钥。",
        ));
    }

    let result = unsafe {
        let slice = if output.cbData == 0 || output.pbData.is_null() {
            &[]
        } else {
            std::slice::from_raw_parts(output.pbData, output.cbData as usize)
        };
        let owned = slice.to_vec();
        if !output.pbData.is_null() {
            LocalFree(output.pbData as _);
        }
        owned
    };
    Ok(result)
}

#[cfg(not(windows))]
fn dpapi_convert(_bytes: &[u8], _encrypt: bool) -> CoreResult<Vec<u8>> {
    Err(CoreError::user("当前平台不支持 Windows DPAPI 密钥加密。"))
}
