//! Comparacao temporaria de temas em Configuracoes > Aparencia: segurar Alt sobre um tema
//! (ou segurar o botao "Comparar") aplica o tema so enquanto a tecla ou o botao estiver
//! pressionado. Nada aqui grava em `config.toml` nem toca no tema em edicao.

/// Estado da comparacao. Cada metodo que muda algo devolve `true` quando o tema a mostrar
/// (`target`) mudou, para o app reaplicar o tema so quando precisa.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ThemeCompare {
    alt_held: bool,
    hovered: Option<String>,
    /// Tema mostrado enquanto o botao "Comparar" esta pressionado.
    held: Option<String>,
    /// Tema ativo antes da ultima troca: o que o botao "Comparar" mostra.
    previous: Option<String>,
}

impl ThemeCompare {
    /// Tema a mostrar agora, se houver comparacao em andamento. O botao vence o Alt.
    pub fn target(&self) -> Option<&str> {
        if self.held.is_some() {
            return self.held.as_deref();
        }
        if self.alt_held {
            self.hovered.as_deref()
        } else {
            None
        }
    }

    pub fn is_comparing(&self) -> bool {
        self.target().is_some()
    }

    /// Alt pressionado ou solto.
    pub fn set_alt(&mut self, held: bool) -> bool {
        self.change(|s| s.alt_held = held)
    }

    /// Cursor entrou num tema.
    pub fn hover_enter(&mut self, id: &str) -> bool {
        let id = id.to_string();
        self.change(|s| s.hovered = Some(id))
    }

    /// Cursor saiu de um tema (ignora a saida de um tema que ja nao era o atual).
    pub fn hover_exit(&mut self, id: &str) -> bool {
        self.change(|s| {
            if s.hovered.as_deref() == Some(id) {
                s.hovered = None;
            }
        })
    }

    /// Tema ativo antes da troca que acabou de acontecer.
    pub fn remember_previous(&mut self, id: &str) {
        self.previous = Some(id.to_string());
    }

    pub fn previous(&self) -> Option<&str> {
        self.previous.as_deref()
    }

    /// Botao "Comparar" pressionado: mostra o tema anterior.
    pub fn press(&mut self) -> bool {
        self.change(|s| s.held = s.previous.clone())
    }

    /// Botao "Comparar" solto (ou o cursor saiu dele).
    pub fn release(&mut self) -> bool {
        self.change(|s| s.held = None)
    }

    /// Configuracoes fechadas ou janela sem foco: encerra a comparacao (o tema anterior
    /// continua lembrado).
    pub fn reset(&mut self) -> bool {
        self.change(|s| {
            s.alt_held = false;
            s.hovered = None;
            s.held = None;
        })
    }

    /// Tema removido do catalogo (recarga): esquece referencias a ele.
    pub fn forget(&mut self, exists: impl Fn(&str) -> bool) -> bool {
        self.change(|s| {
            for slot in [&mut s.hovered, &mut s.held, &mut s.previous] {
                if slot.as_deref().is_some_and(|id| !exists(id)) {
                    *slot = None;
                }
            }
        })
    }

    fn change(&mut self, f: impl FnOnce(&mut Self)) -> bool {
        let before = self.target().map(str::to_string);
        f(self);
        self.target().map(str::to_string) != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alt_over_a_theme_applies_it_only_while_held() {
        let mut c = ThemeCompare::default();
        assert!(!c.hover_enter("dracula"), "so passar o cursor nao compara");
        assert_eq!(c.target(), None);
        assert!(c.set_alt(true));
        assert_eq!(c.target(), Some("dracula"));
        assert!(c.hover_enter("orbit-light"));
        assert_eq!(c.target(), Some("orbit-light"));
        assert!(!c.hover_exit("dracula"), "saida atrasada de outro tema");
        assert!(c.set_alt(false));
        assert_eq!(c.target(), None);
        assert!(!c.set_alt(false));
    }

    #[test]
    fn alt_without_a_theme_under_the_cursor_does_nothing() {
        let mut c = ThemeCompare::default();
        assert!(!c.set_alt(true));
        assert!(!c.is_comparing());
        c.hover_enter("nord");
        assert!(c.hover_exit("nord"));
        assert!(!c.is_comparing());
    }

    #[test]
    fn compare_button_shows_the_previous_theme_until_released() {
        let mut c = ThemeCompare::default();
        assert!(!c.press(), "sem tema anterior nao ha o que comparar");
        c.remember_previous("orbit-dark");
        assert!(c.press());
        assert_eq!(c.target(), Some("orbit-dark"));
        // O botao vence o Alt sobre outro tema.
        c.hover_enter("nord");
        assert!(!c.set_alt(true));
        assert_eq!(c.target(), Some("orbit-dark"));
        assert!(c.release());
        assert_eq!(c.target(), Some("nord"));
        assert!(c.reset());
        assert_eq!(c.target(), None);
        assert_eq!(
            c.previous(),
            Some("orbit-dark"),
            "reset nao esquece o anterior"
        );
    }

    #[test]
    fn removed_themes_are_forgotten() {
        let mut c = ThemeCompare::default();
        c.remember_previous("importado");
        c.press();
        assert!(c.forget(|id| id != "importado"));
        assert_eq!(c.target(), None);
        assert_eq!(c.previous(), None);
    }
}
