//! Gray suggestion after the shell cursor, taken from the workspace's command history:
//! the rest of the newest command that starts with what was typed, or, on an empty
//! prompt, the command that most often came after the last one. `→` accepts it.

use super::*;

/// Commands kept from the saved history file per workspace, with the file's modification
/// time (the file is read again only after it changes).
pub(super) type SavedHistory =
    HashMap<WorkspaceId, (Option<std::time::SystemTime>, Vec<(DateTime<Utc>, String)>)>;

/// What to append to `typed`, from `history` (oldest first).
pub(crate) fn suggest(typed: &str, history: &[&str]) -> Option<String> {
    if typed.trim().is_empty() {
        if !typed.is_empty() {
            return None;
        }
        return next_command(history);
    }
    history
        .iter()
        .rev()
        .find(|cmd| cmd.len() > typed.len() && cmd.starts_with(typed) && !cmd.contains('\n'))
        .map(|cmd| cmd[typed.len()..].to_string())
}

/// The command that most often followed the last one (ties go to the most recent).
fn next_command(history: &[&str]) -> Option<String> {
    let last = *history.last()?;
    let mut counts: HashMap<&str, (usize, usize)> = HashMap::new();
    for (idx, pair) in history.windows(2).enumerate() {
        if pair[0] == last && !pair[1].contains('\n') {
            let entry = counts.entry(pair[1]).or_insert((0, idx));
            entry.0 += 1;
            entry.1 = idx;
        }
    }
    counts
        .into_iter()
        .max_by_key(|(_, (count, recent))| (*count, *recent))
        .map(|(cmd, _)| cmd.to_string())
}

impl OrbitApp {
    /// Recomputes the gray suggestion of a shell session after its screen changed.
    pub(super) fn refresh_suggestion(&mut self, sid: SessionId) {
        if !self.config.prompt_suggestions {
            return;
        }
        let Some(input) = self
            .terminals
            .get(&sid)
            .and_then(|t| t.prompt_input_at_end())
        else {
            if let Some(term) = self.terminals.get_mut(&sid) {
                term.set_ghost_suggestion(None);
            }
            return;
        };
        // fish already suggests from its own history as you type.
        // The session's own shell: resolving the default one again would look through every
        // `PATH` folder on each chunk of output.
        let is_fish = self.session_shells.get(&sid).is_some_and(|program| {
            std::path::Path::new(program)
                .file_stem()
                .is_some_and(|stem| stem.eq_ignore_ascii_case("fish"))
        });
        if !input.is_empty() && is_fish {
            if let Some(term) = self.terminals.get_mut(&sid) {
                term.set_ghost_suggestion(None);
            }
            return;
        }
        let history = self.suggestion_history(sid);
        let refs: Vec<&str> = history.iter().map(String::as_str).collect();
        let ghost = suggest(&input, &refs);
        if let Some(term) = self.terminals.get_mut(&sid) {
            term.set_ghost_suggestion(ghost);
        }
    }

    /// The workspace's commands, oldest first: the saved file plus every open session.
    fn suggestion_history(&mut self, sid: SessionId) -> Vec<String> {
        let Some(ws) = self
            .workspaces
            .iter()
            .find(|w| w.sessions.iter().any(|s| s.id == sid))
        else {
            return Vec::new();
        };
        let ws_id = ws.id;
        let session_ids: Vec<SessionId> = ws.sessions.iter().map(|s| s.id).collect();
        let path = command_history::history_path(self.storage.config_dir(), ws_id);
        let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let cached = self
            .saved_history
            .get(&ws_id)
            .filter(|(at, _)| *at == modified);
        let saved = match cached {
            Some((_, records)) => records.clone(),
            None => {
                let records: Vec<(DateTime<Utc>, String)> = command_history::load(&path)
                    .into_iter()
                    .map(|r| (r.at, r.command))
                    .collect();
                self.saved_history
                    .insert(ws_id, (modified, records.clone()));
                records
            }
        };
        let mut all = saved;
        for id in session_ids {
            if let Some(term) = self.terminals.get(&id) {
                all.extend(
                    term.blocks()
                        .blocks()
                        .iter()
                        .filter(|b| !b.command.trim().is_empty())
                        .map(|b| (b.started_at, b.command.trim().to_string())),
                );
            }
        }
        all.sort_by_key(|(at, _)| *at);
        all.dedup();
        all.into_iter().map(|(_, cmd)| cmd).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_the_newest_command_that_starts_with_the_input() {
        let history = ["git status", "git push origin main", "git pull"];
        assert_eq!(suggest("git p", &history).as_deref(), Some("ull"));
        assert_eq!(
            suggest("git push", &history).as_deref(),
            Some(" origin main")
        );
        assert_eq!(suggest("git pull", &history), None);
        assert_eq!(suggest("cargo", &history), None);
    }

    #[test]
    fn empty_prompt_suggests_what_usually_follows_the_last_command() {
        let history = [
            "cargo build",
            "cargo test",
            "git add -A",
            "git commit",
            "cargo build",
            "cargo run",
            "cargo build",
            "cargo test",
            "cargo build",
        ];
        assert_eq!(suggest("", &history).as_deref(), Some("cargo test"));
        assert_eq!(suggest("", &["ls"]), None);
        assert_eq!(suggest("", &[]), None);
        // Spaces typed but no text: nothing to complete.
        assert_eq!(suggest("  ", &history), None);
    }

    #[test]
    fn ties_go_to_the_most_recent_follow_up() {
        let history = ["make", "make test", "make", "make lint", "make"];
        assert_eq!(suggest("", &history).as_deref(), Some("make lint"));
    }
}
