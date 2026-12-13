//! Atalho global estilo quake: Win + a tecla à esquerda do 1 (o ` no teclado
//! americano, o ' no ABNT2) mostra ou esconde o Orbit de qualquer lugar.
//!
//! No Windows o atalho é registrado com `RegisterHotKey` numa thread própria,
//! que recebe `WM_HOTKEY` na sua fila de mensagens. Quando a assinatura deixa
//! de existir (atalho desligado nas configurações), a thread recebe `WM_QUIT`
//! e desfaz o registro. Nos outros sistemas não há atalho global.

use iced::Subscription;

/// O atalho existe neste sistema.
pub const SUPPORTED: bool = cfg!(windows);

/// Rótulo do atalho para a interface.
pub const LABEL: &str = "Win + `";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Event {
    Pressed,
    /// Outro programa já usa a combinação.
    Unavailable,
}

/// O que fazer com a janela quando o atalho é pressionado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Hide,
    Show,
}

/// Janela visível e em foco: esconde. Escondida, minimizada ou atrás de
/// outra janela: traz para frente.
pub fn toggle_action(hidden: bool, focused: bool) -> Action {
    if !hidden && focused {
        Action::Hide
    } else {
        Action::Show
    }
}

pub fn subscription(enabled: bool) -> Subscription<Event> {
    if !enabled || !SUPPORTED {
        return Subscription::none();
    }
    platform::subscription()
}

#[cfg(windows)]
mod platform {
    use super::Event;
    use iced::futures::{SinkExt, StreamExt};
    use iced::Subscription;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT, MOD_WIN, VK_OEM_3,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetMessageW, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, WM_HOTKEY, WM_QUIT,
        WM_USER,
    };

    const HOTKEY_ID: i32 = 0x0B17;

    /// Encerra a thread do atalho quando a assinatura é descartada.
    struct Guard(u32);

    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: só posta uma mensagem para a fila da thread do atalho.
            unsafe {
                PostThreadMessageW(self.0, WM_QUIT, 0, 0);
            }
        }
    }

    pub fn subscription() -> Subscription<Event> {
        Subscription::run(stream)
    }

    fn stream() -> impl iced::futures::Stream<Item = Event> {
        iced::stream::channel(4, |mut output| async move {
            let (tx, mut rx) = iced::futures::channel::mpsc::unbounded::<Event>();
            let (id_tx, id_rx) = std::sync::mpsc::channel::<u32>();
            let spawned = std::thread::Builder::new()
                .name("orbit-hotkey".into())
                .spawn(move || run(tx, id_tx));
            if spawned.is_err() {
                let _ = output.send(Event::Unavailable).await;
                return;
            }
            let _guard = id_rx.recv().ok().map(Guard);
            while let Some(event) = rx.next().await {
                if output.send(event).await.is_err() {
                    break;
                }
            }
        })
    }

    fn run(
        tx: iced::futures::channel::mpsc::UnboundedSender<Event>,
        id_tx: std::sync::mpsc::Sender<u32>,
    ) {
        // SAFETY: chamadas Win32 sobre a fila desta própria thread; `msg` é
        // uma estrutura local válida durante toda a chamada.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            // Garante que a fila exista antes de alguém postar WM_QUIT nela.
            PeekMessageW(&mut msg, 0, WM_USER, WM_USER, PM_NOREMOVE);
            let _ = id_tx.send(GetCurrentThreadId());
            let registered =
                RegisterHotKey(0, HOTKEY_ID, MOD_WIN | MOD_NOREPEAT, u32::from(VK_OEM_3)) != 0;
            if !registered {
                let _ = tx.unbounded_send(Event::Unavailable);
                return;
            }
            while GetMessageW(&mut msg, 0, 0, 0) > 0 {
                if msg.message == WM_HOTKEY
                    && msg.wParam == HOTKEY_ID as usize
                    && tx.unbounded_send(Event::Pressed).is_err()
                {
                    break;
                }
            }
            UnregisterHotKey(0, HOTKEY_ID);
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::Event;
    use iced::Subscription;

    pub fn subscription() -> Subscription<Event> {
        Subscription::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_hides_only_a_visible_focused_window() {
        assert_eq!(toggle_action(false, true), Action::Hide);
        assert_eq!(toggle_action(false, false), Action::Show);
        assert_eq!(toggle_action(true, false), Action::Show);
        assert_eq!(toggle_action(true, true), Action::Show);
    }

    #[test]
    fn disabled_hotkey_has_no_subscription() {
        // Só garante que montar a assinatura desligada não entra em pânico.
        let _ = subscription(false);
    }
}
