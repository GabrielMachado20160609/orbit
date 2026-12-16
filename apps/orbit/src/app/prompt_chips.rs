//! Chips de contexto à direita do prompt (Configurações > Terminal): a pasta do shell e o
//! branch do Git. A falha do último comando já aparece no próprio bloco.

use super::*;
use crate::terminal::PromptChip;

/// Pasta como o usuário a reconhece: `~` para a pasta pessoal e só as duas últimas partes
/// quando o caminho é longo.
pub(super) fn chip_folder(cwd: &Path, home: Option<&Path>) -> String {
    let (prefix, rest) = match home.and_then(|h| cwd.strip_prefix(h).ok()) {
        Some(rel) => ("~", rel.to_path_buf()),
        None => ("", cwd.to_path_buf()),
    };
    let parts: Vec<String> = rest
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(p) => Some(p.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        return if prefix.is_empty() {
            cwd.display().to_string()
        } else {
            prefix.to_string()
        };
    }
    if parts.len() > 2 {
        return format!("…/{}", parts[parts.len() - 2..].join("/"));
    }
    let joined = parts.join("/");
    if prefix.is_empty() {
        let root = cwd.display().to_string();
        if root.starts_with('/') {
            format!("/{joined}")
        } else {
            root
        }
    } else {
        format!("{prefix}/{joined}")
    }
}

pub(super) fn build_chips(folder: String, branch: Option<String>) -> Vec<PromptChip> {
    let mut chips = vec![PromptChip { text: folder }];
    if let Some(branch) = branch {
        chips.push(PromptChip {
            text: format!("⎇ {branch}"),
        });
    }
    chips
}

impl OrbitApp {
    /// Atualiza os chips de um shell. Sem a opção, ou num agente, não há chips.
    pub(super) fn refresh_prompt_chips(&mut self, session_id: SessionId) {
        let wanted = self.config.prompt_chips && !self.is_agent_session(session_id);
        let chips = if wanted {
            let Some(term) = self.terminals.get(&session_id) else {
                return;
            };
            if term.prompt_cursor_row().is_none() {
                return;
            }
            let cwd = term
                .blocks()
                .current_cwd()
                .map(PathBuf::from)
                .or_else(|| self.session_ref(session_id).map(|s| s.cwd.clone()));
            let Some(cwd) = cwd else {
                return;
            };
            let home = std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(PathBuf::from);
            build_chips(
                chip_folder(&cwd, home.as_deref()),
                detect_git_branch_in_dir(&cwd),
            )
        } else {
            Vec::new()
        };
        if let Some(term) = self.terminals.get_mut(&session_id) {
            term.set_prompt_chips(chips);
        }
    }

    pub(super) fn refresh_all_prompt_chips(&mut self) {
        let ids: Vec<SessionId> = self.terminals.keys().copied().collect();
        for id in ids {
            self.refresh_prompt_chips(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_is_short_and_uses_tilde() {
        let home = Some(Path::new("/home/ana"));
        assert_eq!(chip_folder(Path::new("/home/ana"), home), "~");
        assert_eq!(chip_folder(Path::new("/home/ana/proj"), home), "~/proj");
        assert_eq!(chip_folder(Path::new("/home/ana/a/b/c"), home), "…/b/c");
        assert_eq!(chip_folder(Path::new("/srv/app"), home), "/srv/app");
        assert_eq!(chip_folder(Path::new("/"), home), "/");
    }

    #[test]
    fn branch_chip_only_inside_a_repo() {
        let chips = build_chips("~".into(), Some("main".into()));
        assert_eq!(chips.len(), 2);
        assert_eq!(chips[1].text, "⎇ main");
        assert_eq!(build_chips("~".into(), None).len(), 1);
    }
}
