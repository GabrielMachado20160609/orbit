//! Variáveis de ambiente do usuário: perfis nomeados (por exemplo, "Microsoft Foundry") que
//! o Orbit põe nos terminais e agentes que abre, além das variáveis do sistema.
//!
//! O perfil ativo vale para os projetos que não escolheram outro; sem perfil, as sessões
//! recebem o ambiente de sempre. Valores marcados como segredo nunca vão para o `config.toml`: o app guarda cada
//! um no cofre do sistema e os lê ao ativar o perfil ([`resolve`]).
//!
//! Cada projeto pode escolher o próprio perfil ([`EnvSettings::profile_for`]). Quem cria um
//! processo (terminal, aba de agente ou chamada sem tela) recebe as variáveis já resolvidas
//! do projeto, sem que o Orbit mude as variáveis do próprio processo.

use serde::{Deserialize, Serialize};

/// Uma variável de um perfil. Num segredo, `value` fica vazio: o valor está no cofre.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvVar {
    pub key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub secret: bool,
}

/// Conjunto nomeado de variáveis.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvProfile {
    pub name: String,
    #[serde(default)]
    pub vars: Vec<EnvVar>,
}

/// Perfis salvos e qual está ativo (`config.toml`, tabela `[environment]`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvSettings {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<EnvProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<String>,
}

/// Escolha de um projeto que não usa perfil nenhum, nem o ativo.
pub const NO_PROFILE: &str = "";

fn is_false(value: &bool) -> bool {
    !*value
}

/// Nome de variável aceito: letra ou `_` no começo, depois letras, dígitos ou `_`.
pub fn is_valid_key(key: &str) -> bool {
    let mut chars = key.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Variáveis que o Orbit define para o próprio terminal funcionar; um perfil não as troca.
pub fn is_reserved_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    matches!(upper.as_str(), "TERM" | "COLORTERM") || upper.starts_with("ORBIT_")
}

/// Identificador do segredo no cofre do sistema.
pub fn secret_id(profile: &str, key: &str) -> String {
    format!("Orbit/env/{}/{}", profile.trim(), key.trim())
}

impl EnvSettings {
    pub fn is_default(&self) -> bool {
        self.profiles.is_empty() && self.active.is_none()
    }

    pub fn find(&self, name: &str) -> Option<&EnvProfile> {
        let name = name.trim();
        self.profiles
            .iter()
            .find(|p| p.name.trim().eq_ignore_ascii_case(name))
    }

    /// Perfil ativo, se o nome salvo ainda existe.
    pub fn active_profile(&self) -> Option<&EnvProfile> {
        self.active.as_deref().and_then(|name| self.find(name))
    }

    /// Perfil de um projeto: `None` segue o ativo, [`NO_PROFILE`] não usa nenhum.
    pub fn profile_for(&self, project: Option<&str>) -> Option<&EnvProfile> {
        match project {
            None => self.active_profile(),
            Some(NO_PROFILE) => None,
            Some(name) => self.find(name),
        }
    }

    /// Limpa nomes e chaves, descarta duplicados e garante que nenhum segredo fique com
    /// valor no arquivo.
    pub fn sanitized(mut self) -> Self {
        let mut seen: Vec<String> = Vec::new();
        self.profiles = std::mem::take(&mut self.profiles)
            .into_iter()
            .filter_map(|p| {
                let p = p.sanitized()?;
                let lower = p.name.to_lowercase();
                if seen.contains(&lower) {
                    return None;
                }
                seen.push(lower);
                Some(p)
            })
            .collect();
        self.active = self
            .active
            .take()
            .and_then(|name| self.find(&name).map(|p| p.name.clone()));
        self
    }
}

impl EnvProfile {
    /// `None` quando o perfil não tem nome.
    pub fn sanitized(mut self) -> Option<Self> {
        self.name = self.name.trim().to_string();
        if self.name.is_empty() {
            return None;
        }
        let mut keys: Vec<String> = Vec::new();
        self.vars = std::mem::take(&mut self.vars)
            .into_iter()
            .filter_map(|mut v| {
                v.key = v.key.trim().to_string();
                if !is_valid_key(&v.key) || is_reserved_key(&v.key) {
                    return None;
                }
                let upper = v.key.to_ascii_uppercase();
                if keys.contains(&upper) {
                    return None;
                }
                keys.push(upper);
                if v.secret {
                    v.value.clear();
                }
                Some(v)
            })
            .collect();
        Some(self)
    }

    /// `ANTHROPIC_FOUNDRY_RESOURCE` com endereço em vez do nome do recurso (o Claude Code
    /// recusa; o endereço completo vai em `ANTHROPIC_FOUNDRY_BASE_URL`).
    pub fn foundry_resource_looks_like_url(&self) -> bool {
        self.vars.iter().any(|v| {
            v.key.eq_ignore_ascii_case("ANTHROPIC_FOUNDRY_RESOURCE")
                && (v.value.contains("://") || v.value.contains('.') || v.value.contains('/'))
        })
    }
}

/// Modelo pronto para o Claude Code no Microsoft Foundry. Valores vazios não são exportados
/// até serem preenchidos.
pub fn foundry_template(name: &str) -> EnvProfile {
    let var = |key: &str, value: &str, secret: bool| EnvVar {
        key: key.to_string(),
        value: value.to_string(),
        secret,
    };
    EnvProfile {
        name: name.to_string(),
        vars: vec![
            var("CLAUDE_CODE_USE_FOUNDRY", "1", false),
            var("ANTHROPIC_FOUNDRY_RESOURCE", "", false),
            var("ANTHROPIC_FOUNDRY_API_KEY", "", true),
            var("ANTHROPIC_DEFAULT_OPUS_MODEL", "", false),
            var("ANTHROPIC_DEFAULT_SONNET_MODEL", "", false),
            var("ANTHROPIC_DEFAULT_HAIKU_MODEL", "", false),
        ],
    }
}

/// Resultado de ativar um perfil.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resolved {
    /// Pares prontos para o ambiente dos processos.
    pub vars: Vec<(String, String)>,
    /// Segredos sem valor no cofre (a variável fica de fora).
    pub missing_secrets: Vec<String>,
}

/// Monta as variáveis do perfil. `lookup` recebe o [`secret_id`] e devolve o valor do cofre.
/// Variáveis comuns vazias ficam de fora.
pub fn resolve(profile: &EnvProfile, lookup: impl Fn(&str) -> Option<String>) -> Resolved {
    let mut out = Resolved::default();
    for var in &profile.vars {
        if !is_valid_key(&var.key) || is_reserved_key(&var.key) {
            continue;
        }
        if var.secret {
            match lookup(&secret_id(&profile.name, &var.key)).filter(|v| !v.is_empty()) {
                Some(value) => out.vars.push((var.key.clone(), value)),
                None => out.missing_secrets.push(var.key.clone()),
            }
        } else if !var.value.is_empty() {
            out.vars.push((var.key.clone(), var.value.clone()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn var(key: &str, value: &str, secret: bool) -> EnvVar {
        EnvVar {
            key: key.into(),
            value: value.into(),
            secret,
        }
    }

    #[test]
    fn keys_must_be_shell_identifiers_and_not_reserved() {
        assert!(is_valid_key("ANTHROPIC_FOUNDRY_API_KEY"));
        assert!(is_valid_key("_x1"));
        assert!(!is_valid_key(""));
        assert!(!is_valid_key("1A"));
        assert!(!is_valid_key("A-B"));
        assert!(!is_valid_key("A=B"));
        assert!(!is_valid_key("A B"));
        assert!(is_reserved_key("term"));
        assert!(is_reserved_key("ORBIT_SHELL_INTEGRATION"));
        assert!(!is_reserved_key("PATH"));
    }

    #[test]
    fn sanitize_drops_bad_entries_and_never_keeps_secret_values() {
        let settings = EnvSettings {
            profiles: vec![
                EnvProfile {
                    name: "  Foundry ".into(),
                    vars: vec![
                        var(" A ", "1", false),
                        var("a", "2", false),
                        var("bad key", "x", false),
                        var("TERM", "dumb", false),
                        var("KEY", "leaked", true),
                    ],
                },
                EnvProfile {
                    name: "foundry".into(),
                    vars: vec![],
                },
                EnvProfile {
                    name: "  ".into(),
                    vars: vec![],
                },
            ],
            active: Some("FOUNDRY".into()),
        }
        .sanitized();
        assert_eq!(settings.profiles.len(), 1);
        let p = &settings.profiles[0];
        assert_eq!(p.name, "Foundry");
        assert_eq!(p.vars, vec![var("A", "1", false), var("KEY", "", true)]);
        assert_eq!(settings.active.as_deref(), Some("Foundry"));

        let orphan = EnvSettings {
            profiles: vec![],
            active: Some("gone".into()),
        }
        .sanitized();
        assert!(orphan.active.is_none());
        assert!(orphan.is_default());
    }

    #[test]
    fn resolve_reads_secrets_from_the_store_and_skips_empty_values() {
        let profile = foundry_template("Foundry");
        let resolved = resolve(&profile, |id| {
            (id == "Orbit/env/Foundry/ANTHROPIC_FOUNDRY_API_KEY").then(|| "k".to_string())
        });
        assert_eq!(
            resolved.vars,
            vec![
                ("CLAUDE_CODE_USE_FOUNDRY".to_string(), "1".to_string()),
                ("ANTHROPIC_FOUNDRY_API_KEY".to_string(), "k".to_string()),
            ]
        );
        assert!(resolved.missing_secrets.is_empty());

        let missing = resolve(&profile, |_| None);
        assert_eq!(missing.missing_secrets, vec!["ANTHROPIC_FOUNDRY_API_KEY"]);
        assert_eq!(missing.vars.len(), 1);
    }

    #[test]
    fn toml_round_trip_keeps_secret_values_out() {
        let mut profile = foundry_template("Foundry");
        profile.vars[1].value = "my-resource".into();
        let settings = EnvSettings {
            profiles: vec![profile],
            active: Some("Foundry".into()),
        };
        let text = toml::to_string(&settings).unwrap();
        assert!(text.contains("ANTHROPIC_FOUNDRY_RESOURCE"), "{text}");
        assert!(text.contains("secret = true"), "{text}");
        let back: EnvSettings = toml::from_str(&text).unwrap();
        assert_eq!(back, settings);
    }

    #[test]
    fn foundry_resource_url_is_flagged() {
        let mut profile = foundry_template("F");
        assert!(!profile.foundry_resource_looks_like_url());
        profile.vars[1].value = "my-resource".into();
        assert!(!profile.foundry_resource_looks_like_url());
        profile.vars[1].value = "https://my-resource.services.ai.azure.com".into();
        assert!(profile.foundry_resource_looks_like_url());
    }

    #[test]
    fn project_profile_wins_over_the_active_one() {
        let settings = EnvSettings {
            profiles: vec![foundry_template("Trabalho"), foundry_template("Pessoal")],
            active: Some("Trabalho".into()),
        };
        let name = |project: Option<&str>| settings.profile_for(project).map(|p| p.name.as_str());
        assert_eq!(name(None), Some("Trabalho"));
        assert_eq!(name(Some("pessoal")), Some("Pessoal"));
        assert_eq!(name(Some(NO_PROFILE)), None);
        // Um perfil que sumiu não troca para o ativo sem avisar.
        assert_eq!(name(Some("apagado")), None);
    }
}
