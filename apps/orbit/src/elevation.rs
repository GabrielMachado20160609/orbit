//! Se este processo roda com mais poder que os outros programas do mesmo usuário.
//!
//! No Windows, "Executar como administrador" dá ao Orbit um poder que os outros programas da
//! pessoa não têm. Com a API local ligada, qualquer um deles poderia digitar comandos num
//! terminal de administrador; por isso ela não liga nesse caso.

use std::sync::OnceLock;

pub fn elevated() -> bool {
    static ELEVATED: OnceLock<bool> = OnceLock::new();
    *ELEVATED.get_or_init(imp::elevated)
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenElevationType, TokenElevationTypeFull, TOKEN_ELEVATION_TYPE,
        TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    /// `TokenElevationTypeFull`: há um par sem privilégio, que é o dos outros programas. Com o
    /// UAC desligado (ou conta comum) todos têm o mesmo poder e nada muda.
    pub fn elevated() -> bool {
        let mut token: HANDLE = 0;
        let mut kind: TOKEN_ELEVATION_TYPE = 0;
        let mut size = 0u32;
        // SAFETY: ponteiros para variáveis locais do tamanho informado; o handle é fechado.
        unsafe {
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return false;
            }
            let ok = GetTokenInformation(
                token,
                TokenElevationType,
                std::ptr::addr_of_mut!(kind).cast(),
                std::mem::size_of::<TOKEN_ELEVATION_TYPE>() as u32,
                &mut size,
            );
            CloseHandle(token);
            ok != 0 && kind == TokenElevationTypeFull
        }
    }
}

#[cfg(not(windows))]
mod imp {
    /// Fora do Windows a pasta de configuração do root já é outra, e o arquivo com o código
    /// só abre para o dono.
    pub fn elevated() -> bool {
        false
    }
}
