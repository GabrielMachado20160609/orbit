//! What an agent did since it was last counted, for Activity Insights.

use super::*;

/// A request left open longer than this belongs to a tab that is gone.
const AT_WORK_HOURS: i64 = 12;

pub(super) fn is_at_work(record: &Record, now: DateTime<Utc>) -> bool {
    record.after.is_none() && now - record.before.at < Duration::hours(AT_WORK_HOURS)
}

/// Changes and commits of an agent not reported before.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentDelta {
    /// Worktree the changes are in.
    pub root: PathBuf,
    pub files: Vec<FileChange>,
    /// Commits the agent made, oldest first.
    pub commits: Vec<String>,
}

impl UndoRepo {
    /// What changed up to the end of the last request of `session` and was not taken before, so
    /// overlapping agents and repeated ends count each change once.
    ///
    /// File changes are dropped when the branch changed or `HEAD` gained commits that are not
    /// the agent's (a pull, a rebase, a cherry-pick): only the agent's own commits count then.
    pub fn take_agent_delta(&self, session: Uuid) -> Result<Option<AgentDelta>> {
        let lock = lock_for(&self.dir);
        let _held = hold(&lock);
        let mut all = self.load();
        let Some(index) = index_of_last(&all.records, session) else {
            return Ok(None);
        };
        let record = all.records[index].clone();
        let Some(to) = record.after.clone() else {
            return Ok(None);
        };
        let from = all.counted.clone().unwrap_or_else(|| record.before.clone());
        all.counted = Some(to.clone());
        self.save(&mut all)?;
        if record.interrupted || from.at > to.at {
            return Ok(None);
        }
        let (commits, foreign) = self.commits_between(&from, &to);
        let mut files = Vec::new();
        if !foreign && from.branch == to.branch {
            let saved: BTreeSet<&String> = all
                .records
                .iter()
                .filter(|r| r.after.as_ref().is_none_or(|after| after.at >= from.at))
                .flat_map(|r| &r.saved_by_user)
                .collect();
            files = self.compare(&from, &to)?;
            files.retain(|file| !saved.contains(&file.path));
        }
        Ok(Some(AgentDelta {
            root: self.root.clone(),
            files,
            commits,
        }))
    }

    /// Commits `HEAD` gained that were authored and committed here since `from`, and whether it
    /// also gained any other. Merges are left out.
    fn commits_between(&self, from: &Snapshot, to: &Snapshot) -> (Vec<String>, bool) {
        let Some(head) = to.head.as_deref() else {
            return (Vec::new(), false);
        };
        if from.head.as_deref() == Some(head) {
            return (Vec::new(), false);
        }
        let range = match &from.head {
            Some(old) => format!("{old}..{head}"),
            None => head.to_string(),
        };
        let read = |args: &[&str]| self.user(args).map(text).unwrap_or_default();
        let email = read(&["config", "user.email"]);
        let log = read(&[
            "log",
            "--no-merges",
            "--reverse",
            "--no-show-signature",
            "--format=%H%x09%at%x09%ct%x09%ce",
            &range,
        ]);
        let since = from.at.timestamp();
        let mut commits = Vec::new();
        let mut foreign = false;
        for line in log.lines() {
            let mut fields = line.split('\t');
            let oid = fields.next().unwrap_or_default();
            let mut recent = || {
                fields
                    .next()
                    .and_then(|at| at.parse::<i64>().ok())
                    .is_some_and(|at| at >= since)
            };
            let (authored, committed) = (recent(), recent());
            if authored && committed && fields.next() == Some(email.as_str()) && !email.is_empty() {
                commits.push(oid.to_string());
            } else {
                foreign = true;
            }
        }
        (commits, foreign)
    }
}
