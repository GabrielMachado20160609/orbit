//! Comparação de texto tolerante a acentos e maiúsculas, para as buscas do app.
//!
//! `fold_char` troca cada caractere por um só caractere (minúsculo e sem acento), então as
//! posições continuam alinhadas com o texto original. Isso importa para quem pontua limites de
//! palavra olhando o texto original, como a paleta.

/// Minúsculo e sem acento, sempre um caractere por caractere.
pub fn fold_char(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å'
        | 'Ā' | 'Ă' | 'Ą' => 'a',
        'ç' | 'ć' | 'č' | 'Ç' | 'Ć' | 'Č' => 'c',
        'ď' | 'Ď' => 'd',
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' | 'È' | 'É' | 'Ê' | 'Ë' | 'Ē' | 'Ė' | 'Ę'
        | 'Ě' => 'e',
        'ğ' | 'Ğ' => 'g',
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'į' | 'ı' | 'Ì' | 'Í' | 'Î' | 'Ï' | 'Ī' | 'Į' | 'İ' => {
            'i'
        }
        'ł' | 'Ł' => 'l',
        'ñ' | 'ń' | 'ň' | 'Ñ' | 'Ń' | 'Ň' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' | 'Ō'
        | 'Ő' => 'o',
        'ř' | 'Ř' => 'r',
        'ś' | 'š' | 'ş' | 'Ś' | 'Š' | 'Ş' => 's',
        'ť' | 'ţ' | 'Ť' | 'Ţ' => 't',
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' | 'ų' | 'Ù' | 'Ú' | 'Û' | 'Ü' | 'Ū' | 'Ů' | 'Ű'
        | 'Ų' => 'u',
        'ý' | 'ÿ' | 'Ý' | 'Ÿ' => 'y',
        'ź' | 'ż' | 'ž' | 'Ź' | 'Ż' | 'Ž' => 'z',
        c if c.is_ascii() => c.to_ascii_lowercase(),
        // Outros alfabetos: minúscula simples quando ela é um caractere só.
        c => {
            let mut lower = c.to_lowercase();
            match (lower.next(), lower.next()) {
                (Some(l), None) => l,
                _ => c,
            }
        }
    }
}

/// Texto inteiro em minúsculas e sem acentos.
pub fn fold(s: &str) -> String {
    s.chars().map(fold_char).collect()
}

/// `true` se `needle` (já dobrado) começa uma palavra em `hay` (já dobrado).
pub fn starts_word(hay: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    hay.match_indices(needle).any(|(i, _)| {
        hay[..i]
            .chars()
            .next_back()
            .is_none_or(|p| !p.is_alphanumeric())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_accents_and_case_one_to_one() {
        assert_eq!(fold("Configurações de Ação"), "configuracoes de acao");
        assert_eq!(fold("ÁRVORE Çedilha"), "arvore cedilha");
        assert_eq!(fold("Straße"), "straße");
        for s in ["Configurações", "İstanbul", "ΑΒΓ", "日本"] {
            assert_eq!(fold(s).chars().count(), s.chars().count(), "{s}");
        }
    }

    #[test]
    fn word_starts() {
        assert!(starts_word("revisao do pipeline", "pipe"));
        assert!(starts_word("revisao do pipeline", "revi"));
        assert!(!starts_word("revisao do pipeline", "ipe"));
        assert!(starts_word("a/b-c", "c"));
        assert!(starts_word("x", ""));
    }
}
