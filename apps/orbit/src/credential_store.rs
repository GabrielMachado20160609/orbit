//! Gerenciador de Credenciais do Windows (credenciais genéricas), usado pelo token do Azure
//! DevOps e pelos segredos dos perfis de ambiente. Os valores são lidos só na hora do uso e
//! nunca vão para arquivo, log ou estado da interface.

#![cfg(windows)]

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Security::Credentials::{
    CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
    CRED_TYPE_GENERIC,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Valor guardado em `target`, se houver e não for vazio.
pub fn read(target: &str) -> Option<String> {
    let name = wide(target);
    let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: `name` é UTF-16 terminado em zero e vive durante a chamada; `cred` recebe
    // um bloco alocado pelo sistema que liberamos com CredFree logo abaixo.
    let ok = unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred) };
    if ok == 0 || cred.is_null() {
        return None;
    }
    // SAFETY: CredReadW teve sucesso, então `cred` aponta para um CREDENTIALW válido cujo
    // blob tem `CredentialBlobSize` bytes.
    let value = unsafe {
        let c = &*cred;
        if c.CredentialBlob.is_null() {
            None
        } else {
            let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
            String::from_utf8(bytes.to_vec()).ok()
        }
    };
    // SAFETY: libera o bloco devolvido por CredReadW, uma única vez.
    unsafe { CredFree(cred as *const core::ffi::c_void) };
    value.filter(|v| !v.trim().is_empty())
}

/// Grava `secret` em `target`. O erro é o código do Windows.
pub fn write(target: &str, secret: &str) -> Result<(), u32> {
    let name = wide(target);
    let user = wide("Orbit");
    let mut blob = secret.as_bytes().to_vec();
    // SAFETY: CREDENTIALW é uma struct C simples; zero é um valor inicial válido.
    let mut cred: CREDENTIALW = unsafe { std::mem::zeroed() };
    cred.Type = CRED_TYPE_GENERIC;
    cred.TargetName = name.as_ptr() as *mut u16;
    cred.UserName = user.as_ptr() as *mut u16;
    cred.CredentialBlobSize = blob.len() as u32;
    cred.CredentialBlob = blob.as_mut_ptr();
    cred.Persist = CRED_PERSIST_LOCAL_MACHINE;
    // SAFETY: todos os ponteiros apontam para buffers vivos até o fim da chamada.
    let ok = unsafe { CredWriteW(&cred, 0) };
    blob.fill(0);
    if ok == 0 {
        // SAFETY: lê o erro da chamada anterior nesta thread.
        Err(unsafe { GetLastError() })
    } else {
        Ok(())
    }
}

/// Apaga `target`. Falso se o Windows recusou (inclusive quando não existia).
pub fn delete(target: &str) -> bool {
    let name = wide(target);
    // SAFETY: `name` é UTF-16 terminado em zero e vive durante a chamada.
    unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) != 0 }
}
