//! Máscara aplicada a tudo que sai pela API: os segredos do cofre em uso (valor exato) e o que
//! tiver cara de token, senha ou credencial em URL ([`orbit_core::secrets::mask_secrets`]).

use orbit_core::secrets::{mask_secrets, MASK};
use serde_json::Value;

/// Valores menores que isto não são procurados: `1` ou `true` marcariam a tela inteira.
const MIN_SECRET_LEN: usize = 6;

pub fn mask_text(text: &str, known: &[String]) -> String {
    let mut out = text.to_string();
    for secret in known {
        if secret.len() >= MIN_SECRET_LEN && out.contains(secret.as_str()) {
            out = out.replace(secret.as_str(), MASK);
        }
    }
    mask_secrets(&out).0
}

/// Mascara cada texto de `value`, em qualquer profundidade.
pub fn mask_value(value: &mut Value, known: &[String]) {
    match value {
        Value::String(text) => {
            let masked = mask_text(text, known);
            if masked != *text {
                *text = masked;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| mask_value(v, known)),
        Value::Object(map) => map.values_mut().for_each(|v| mask_value(v, known)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hides_vault_values_and_token_shapes_at_any_depth() {
        let known = vec!["chave-do-cofre".to_string(), "1".to_string()];
        let mut value = json!({
            "output": "KEY=chave-do-cofre porta 1",
            "lines": [{"text": "postgres://u:s3nha@db"}],
            "exit_code": 1
        });
        mask_value(&mut value, &known);
        assert_eq!(
            value,
            json!({
                "output": format!("KEY={MASK} porta 1"),
                "lines": [{"text": format!("postgres://u:{MASK}@db")}],
                "exit_code": 1
            })
        );
    }
}
