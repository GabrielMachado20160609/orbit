use crate::i18n::trf;
use std::fs;
use std::io;
use std::ops::Range;
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::storage::atomic_write;

/// File name for user-configurable smart link rules in Orbit's config directory.
pub const LINKS_FILE_NAME: &str = "links.toml";

/// Single user-defined regex link rule loaded from `links.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkRuleConfig {
    pub name: String,
    pub pattern: String,
    pub url: String,
}

/// Root TOML structure of `links.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LinksConfigFile {
    pub rules: Vec<LinkRuleConfig>,
}

/// Editable bookmark saved per workspace in the "Links do projeto" panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectLink {
    pub id: Uuid,
    pub name: String,
    pub url: String,
}

impl Default for ProjectLink {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: String::new(),
            url: String::new(),
        }
    }
}

impl ProjectLink {
    pub fn new(name: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            url: url.into(),
        }
    }

    pub fn sanitized(mut self) -> Self {
        self.name = self.name.trim().to_string();
        self.url = self.url.trim().to_string();
        self
    }

    pub fn is_valid(&self) -> bool {
        !self.name.trim().is_empty() && !self.url.trim().is_empty()
    }
}

/// Per-workspace Azure DevOps organization and project used to expand `AB#1234` links.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AzureDevOpsConfig {
    pub org: String,
    pub project: String,
}

impl AzureDevOpsConfig {
    pub fn sanitized(mut self) -> Self {
        self.org = self.org.trim().to_string();
        self.project = self.project.trim().to_string();
        self
    }

    pub fn is_configured(&self) -> bool {
        !self.org.trim().is_empty() && !self.project.trim().is_empty()
    }
}

/// Parsed git remote metadata extracted from `git remote get-url origin`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRemoteInfo {
    pub host: String,
    pub owner: String,
    pub repo: String,
    pub web_url: String,
}

impl GitRemoteInfo {
    pub fn is_github(&self) -> bool {
        self.host.eq_ignore_ascii_case("github.com")
    }
}

/// Contextual variables for expanding placeholders in smart link templates for a workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceLinkContext {
    pub azure_org: Option<String>,
    pub azure_project: Option<String>,
    pub git_owner: Option<String>,
    pub git_repo: Option<String>,
}

impl WorkspaceLinkContext {
    pub fn from_workspace(azure: &AzureDevOpsConfig, remote: Option<&GitRemoteInfo>) -> Self {
        let org = azure.org.trim();
        let project = azure.project.trim();
        Self {
            azure_org: (!org.is_empty()).then(|| org.to_string()),
            azure_project: (!project.is_empty()).then(|| project.to_string()),
            git_owner: remote.map(|r| r.owner.clone()),
            git_repo: remote.map(|r| r.repo.clone()),
        }
    }
}

/// Target resolved from a detected smart link span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    /// Web URL (opened via centralized `open_url`).
    Url(String),
    /// Local file reference with optional 1-based line and column (opened in editor).
    File {
        raw_path: String,
        line: Option<usize>,
        col: Option<usize>,
    },
    /// Vault wiki-link `[[note]]` (hook for M11 vault; falls back to `.md` file lookup).
    Note(String),
}

/// A single smart link span detected within a line of text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedLink {
    /// Byte range within the source line.
    pub byte_range: Range<usize>,
    /// Unicode scalar (character) range within the source line.
    pub char_range: Range<usize>,
    /// Resolved link target.
    pub target: LinkTarget,
    /// Rule name that produced this match (built-in or custom).
    pub rule_name: String,
}

/// Parsed file path reference (`path:line[:col]`, `path(line,col)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPathLink {
    pub raw_path: String,
    pub line: Option<usize>,
    pub col: Option<usize>,
}

/// Default `links.toml` content seeded with commented examples on first run.
pub fn default_links_toml_template() -> &'static str {
    r#"# Orbit Smart Links configuration (links.toml)
#
# Built-in patterns are always active:
#   - HTTP/HTTPS URLs (https://..., http://...)
#   - Azure DevOps work items: AB#1234 (requires org/project configured per workspace)
#   - GitHub issues/PRs: owner/repo#123 and #123 (uses workspace git origin remote)
#   - File paths with optional :line[:col] or (line,col)
#   - Vault notes: [[Note Title]]
#
# Define additional custom rules below. Available URL placeholders:
#   {0}       full regex match
#   {1}, {2}  capture groups 1, 2, ...
#   {org}     workspace Azure DevOps organization
#   {project} workspace Azure DevOps project
#   {owner}   workspace git remote owner
#   {repo}    workspace git remote repository
#
# Example — Jira ticket:
# [[rules]]
# name = "Jira"
# pattern = '\b([A-Z]{2,10}-\d+)\b'
# url = "https://your-domain.atlassian.net/browse/{1}"
#
# Example — Linear issue:
# [[rules]]
# name = "Linear"
# pattern = '\b([A-Z]{2,6}-\d+)\b'
# url = "https://linear.app/your-team/issue/{1}"
#
# Example — Azure DevOps PR in workspace org/project:
# [[rules]]
# name = "Azure PR"
# pattern = '\bPR#(\d+)\b'
# url = "https://dev.azure.com/{org}/{project}/_git/{repo}/pullrequest/{1}"
"#
}

/// Seed `links.toml` with commented examples if it does not already exist.
/// Returns `Ok(true)` if the file was created, `Ok(false)` if it already existed.
pub fn seed_links_config_if_missing(path: &Path) -> io::Result<bool> {
    if path.exists() {
        return Ok(false);
    }
    atomic_write(path, default_links_toml_template().as_bytes())?;
    Ok(true)
}

/// Load `links.toml` from disk, returning the parsed config and any non-fatal warnings.
pub fn load_links_config(path: &Path) -> (LinksConfigFile, Vec<String>) {
    let Ok(raw) = fs::read_to_string(path) else {
        return (LinksConfigFile::default(), Vec::new());
    };
    match toml::from_str::<LinksConfigFile>(&raw) {
        Ok(cfg) => (cfg, Vec::new()),
        Err(err) => (
            LinksConfigFile::default(),
            vec![trf(
                "Erro ao ler {path}: {err}",
                &[("path", &path.display()), ("err", &err)],
            )],
        ),
    }
}

/// Parse a `git remote get-url origin` URL (HTTPS, HTTP, SCP-style SSH, or `ssh://`)
/// into [`GitRemoteInfo`].
pub fn parse_git_remote_url(raw: &str) -> Option<GitRemoteInfo> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let (host, path_part) = if let Some(rest) = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .or_else(|| trimmed.strip_prefix("ssh://"))
        .or_else(|| trimmed.strip_prefix("git://"))
    {
        let (authority, path) = rest.split_once('/')?;
        let host_with_port = authority
            .rsplit_once('@')
            .map(|(_, h)| h)
            .unwrap_or(authority);
        let host = host_with_port
            .split_once(':')
            .map(|(h, _)| h)
            .unwrap_or(host_with_port);
        (host, path)
    } else if let Some((left, path)) = trimmed.split_once(':') {
        // SCP-style SSH: `git@github.com:owner/repo.git`
        if left.contains('/') || left.is_empty() {
            return None;
        }
        let host = left.rsplit_once('@').map(|(_, h)| h).unwrap_or(left);
        (host, path)
    } else {
        return None;
    };

    let host = host.trim();
    if host.is_empty() {
        return None;
    }

    let cleaned_path = path_part
        .trim()
        .trim_start_matches('/')
        .trim_end_matches('/');
    let cleaned_path = cleaned_path.strip_suffix(".git").unwrap_or(cleaned_path);
    let segments: Vec<&str> = cleaned_path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.len() < 2 {
        return None;
    }

    let owner = segments[segments.len() - 2].to_string();
    let repo = segments[segments.len() - 1].to_string();
    let full_path = segments.join("/");
    let web_url = format!("https://{host}/{full_path}");

    Some(GitRemoteInfo {
        host: host.to_string(),
        owner,
        repo,
        web_url,
    })
}

/// Detect the `origin` git remote for `dir` by invoking `git remote get-url origin`.
pub fn detect_git_remote_in_dir(dir: &Path) -> Option<GitRemoteInfo> {
    if !dir.is_dir() {
        return None;
    }

    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(["remote", "get-url", "origin"]);

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    parse_git_remote_url(&stdout)
}

/// Generate automatic suggested project links from a detected GitHub remote.
pub fn suggested_github_links(remote: &GitRemoteInfo) -> Vec<ProjectLink> {
    if !remote.is_github() {
        return vec![ProjectLink::new("Repositório", remote.web_url.clone())];
    }
    let base = format!("https://github.com/{}/{}", remote.owner, remote.repo);
    vec![
        ProjectLink::new("Repositório", base.clone()),
        ProjectLink::new("Issues", format!("{base}/issues")),
        ProjectLink::new("Pull Requests", format!("{base}/pulls")),
        ProjectLink::new("Actions", format!("{base}/actions")),
    ]
}

/// Compiled custom rule ready for fast line scanning.
#[derive(Debug, Clone)]
pub struct CompiledLinkRule {
    pub name: String,
    pub regex: Regex,
    pub url_template: String,
}

/// Smart link detector combining built-in patterns and compiled `links.toml` custom rules.
#[derive(Debug, Clone, Default)]
pub struct LinkDetector {
    custom_rules: Vec<CompiledLinkRule>,
    /// Rules of the project on screen (`.orbit/project.toml`), after the built-in ones.
    repo_rules: Vec<CompiledLinkRule>,
}

impl LinkDetector {
    /// Compile a [`LinksConfigFile`] into a [`LinkDetector`], returning non-fatal warnings
    /// for any invalid rule regexes.
    pub fn from_config(config: &LinksConfigFile) -> (Self, Vec<String>) {
        let mut custom_rules = Vec::new();
        let mut warnings = Vec::new();

        for rule in &config.rules {
            let name = rule.name.trim();
            let pattern = rule.pattern.trim();
            let url = rule.url.trim();
            if name.is_empty() || pattern.is_empty() || url.is_empty() {
                warnings.push(trf(
                    "Regra de link ignorada por campos vazios: '{name}'",
                    &[("name", &rule.name)],
                ));
                continue;
            }
            match Regex::new(pattern) {
                Ok(regex) => custom_rules.push(CompiledLinkRule {
                    name: name.to_string(),
                    regex,
                    url_template: url.to_string(),
                }),
                Err(err) => warnings.push(trf(
                    "Regex inválido na regra de link '{name}': {err}",
                    &[("name", &name), ("err", &err)],
                )),
            }
        }

        (
            Self {
                custom_rules,
                repo_rules: Vec::new(),
            },
            warnings,
        )
    }

    /// Seed `links.toml` if missing, load it, and build a [`LinkDetector`].
    pub fn load_or_seed(path: &Path) -> (Self, Vec<String>) {
        let _ = seed_links_config_if_missing(path);
        let (cfg, mut warnings) = load_links_config(path);
        let (detector, mut rule_warnings) = Self::from_config(&cfg);
        warnings.append(&mut rule_warnings);
        (detector, warnings)
    }

    /// Replace the project rules. They must have passed `project_config::check_link_rule`.
    pub fn set_repo_rules(&mut self, rules: &[LinkRuleConfig]) {
        self.repo_rules = rules
            .iter()
            .filter_map(|rule| {
                Some(CompiledLinkRule {
                    name: rule.name.clone(),
                    regex: regex::RegexBuilder::new(&rule.pattern)
                        .size_limit(1 << 16)
                        .build()
                        .ok()?,
                    url_template: rule.url.clone(),
                })
            })
            .collect();
    }

    pub fn custom_rules(&self) -> &[CompiledLinkRule] {
        &self.custom_rules
    }

    /// Detect all non-overlapping smart link spans in `line`, ordered left-to-right.
    pub fn detect_in_line(&self, line: &str, ctx: &WorkspaceLinkContext) -> Vec<DetectedLink> {
        if line.is_empty() {
            return Vec::new();
        }

        // Priority order (lower = higher precedence):
        // 0: Explicit HTTP/HTTPS URLs
        // 1: Custom rules from links.toml (in declaration order)
        // 2: Vault wikilinks [[note]]
        // 3: Azure DevOps AB#1234
        // 4: GitHub owner/repo#123
        // 5: GitHub #123
        // 6: File paths (path:line[:col], path(line,col), or recognizable paths)
        struct Candidate {
            priority: usize,
            byte_range: Range<usize>,
            target: LinkTarget,
            rule_name: String,
        }

        let mut candidates: Vec<Candidate> = Vec::new();

        // 0. Explicit URLs
        for m in url_regex().find_iter(line) {
            let trimmed_end = trim_url_trailing_punctuation(&line[m.start()..m.end()]);
            if trimmed_end > 0 {
                let end = m.start() + trimmed_end;
                let url = line[m.start()..end].to_string();
                candidates.push(Candidate {
                    priority: 0,
                    byte_range: m.start()..end,
                    target: LinkTarget::Url(url),
                    rule_name: "URL".to_string(),
                });
            }
        }

        // 1. Custom rules from links.toml
        for (idx, rule) in self.custom_rules.iter().enumerate() {
            for caps in rule.regex.captures_iter(line) {
                let Some(full) = caps.get(0) else {
                    continue;
                };
                if full.start() == full.end() {
                    continue;
                }
                if let Some(url) = expand_url_template(&rule.url_template, &caps, ctx) {
                    candidates.push(Candidate {
                        priority: 10 + idx,
                        byte_range: full.start()..full.end(),
                        target: LinkTarget::Url(url),
                        rule_name: rule.name.clone(),
                    });
                }
            }
        }

        let builtin_base = 10 + self.custom_rules.len();

        // 2. Vault wikilinks: [[Note]] or [[Note|Alias]]
        for caps in wikilink_regex().captures_iter(line) {
            let Some(full) = caps.get(0) else {
                continue;
            };
            let Some(inner) = caps.get(1) else {
                continue;
            };
            let target_note = inner.as_str().split('|').next().unwrap_or("").trim();
            if !target_note.is_empty() {
                candidates.push(Candidate {
                    priority: builtin_base,
                    byte_range: full.start()..full.end(),
                    target: LinkTarget::Note(target_note.to_string()),
                    rule_name: "Nota".to_string(),
                });
            }
        }

        // 3. Azure DevOps work item: AB#1234
        if let (Some(org), Some(project)) = (&ctx.azure_org, &ctx.azure_project) {
            for caps in azure_ab_regex().captures_iter(line) {
                let Some(full) = caps.get(0) else {
                    continue;
                };
                let Some(id) = caps.get(1) else {
                    continue;
                };
                candidates.push(Candidate {
                    priority: builtin_base + 1,
                    byte_range: full.start()..full.end(),
                    target: LinkTarget::Url(format!(
                        "https://dev.azure.com/{org}/{project}/_workitems/edit/{}",
                        id.as_str()
                    )),
                    rule_name: "Azure DevOps".to_string(),
                });
            }
        }

        // 4. GitHub cross-repo issue/PR: owner/repo#123
        for caps in github_qualified_issue_regex().captures_iter(line) {
            let Some(full) = caps.get(0) else {
                continue;
            };
            // Ensure preceding char isn't alphanumeric, '/', '-', '_', or '.'
            if let Some(prev) = line[..full.start()].chars().next_back() {
                if prev.is_alphanumeric() || matches!(prev, '/' | '-' | '_' | '.' | ':') {
                    continue;
                }
            }
            let (Some(owner), Some(repo), Some(num)) = (caps.get(1), caps.get(2), caps.get(3))
            else {
                continue;
            };
            candidates.push(Candidate {
                priority: builtin_base + 2,
                byte_range: full.start()..full.end(),
                target: LinkTarget::Url(format!(
                    "https://github.com/{}/{}/issues/{}",
                    owner.as_str(),
                    repo.as_str(),
                    num.as_str()
                )),
                rule_name: "GitHub Issue".to_string(),
            });
        }

        // 5. GitHub local-repo issue/PR: #123
        if let (Some(owner), Some(repo)) = (&ctx.git_owner, &ctx.git_repo) {
            for caps in github_short_issue_regex().captures_iter(line) {
                let Some(full) = caps.get(0) else {
                    continue;
                };
                if let Some(prev) = line[..full.start()].chars().next_back() {
                    if prev.is_alphanumeric() || matches!(prev, '#' | '&' | '/' | '_' | '-') {
                        continue;
                    }
                }
                if let Some(next) = line[full.end()..].chars().next() {
                    if next.is_alphanumeric() || next == '_' {
                        continue;
                    }
                }
                let Some(num) = caps.get(1) else {
                    continue;
                };
                candidates.push(Candidate {
                    priority: builtin_base + 3,
                    byte_range: full.start()..full.end(),
                    target: LinkTarget::Url(format!(
                        "https://github.com/{owner}/{repo}/issues/{}",
                        num.as_str()
                    )),
                    rule_name: "GitHub Issue".to_string(),
                });
            }
        }

        // Rules declared by the project.
        for (idx, rule) in self.repo_rules.iter().enumerate() {
            for caps in rule.regex.captures_iter(line) {
                let Some(full) = caps.get(0).filter(|m| !m.is_empty()) else {
                    continue;
                };
                if let Some(url) = expand_url_template(&rule.url_template, &caps, ctx) {
                    if crate::project_config::check_expanded_rule_url(&rule.url_template, &url)
                        .is_err()
                    {
                        continue;
                    }
                    candidates.push(Candidate {
                        priority: builtin_base + 4 + idx,
                        byte_range: full.start()..full.end(),
                        target: LinkTarget::Url(url),
                        rule_name: rule.name.clone(),
                    });
                }
            }
        }

        // 6. File paths with :line or recognizable path structure
        for (range, parsed) in scan_file_path_candidates(line) {
            candidates.push(Candidate {
                priority: builtin_base + 4 + self.repo_rules.len(),
                byte_range: range,
                target: LinkTarget::File {
                    raw_path: parsed.raw_path,
                    line: parsed.line,
                    col: parsed.col,
                },
                rule_name: "Arquivo".to_string(),
            });
        }

        // Resolve overlaps deterministically: higher priority first, then earlier start, then longer span.
        candidates.sort_by(|a, b| {
            a.priority
                .cmp(&b.priority)
                .then_with(|| a.byte_range.start.cmp(&b.byte_range.start))
                .then_with(|| b.byte_range.len().cmp(&a.byte_range.len()))
        });

        let mut accepted: Vec<Candidate> = Vec::new();
        for cand in candidates {
            let overlaps = accepted.iter().any(|existing| {
                cand.byte_range.start < existing.byte_range.end
                    && existing.byte_range.start < cand.byte_range.end
            });
            if !overlaps {
                accepted.push(cand);
            }
        }

        accepted.sort_by_key(|c| c.byte_range.start);

        // Precompute byte -> char index mapping for accurate UTF-8 column offsets.
        let byte_to_char = |byte_idx: usize| -> usize { line[..byte_idx].chars().count() };

        accepted
            .into_iter()
            .map(|c| DetectedLink {
                char_range: byte_to_char(c.byte_range.start)..byte_to_char(c.byte_range.end),
                byte_range: c.byte_range,
                target: c.target,
                rule_name: c.rule_name,
            })
            .collect()
    }

    /// Return the detected link covering Unicode character column `char_col`, if any.
    pub fn detect_at_char_col(
        &self,
        line: &str,
        char_col: usize,
        ctx: &WorkspaceLinkContext,
    ) -> Option<DetectedLink> {
        self.detect_in_line(line, ctx)
            .into_iter()
            .find(|link| char_col >= link.char_range.start && char_col < link.char_range.end)
    }
}

/// Expand `{0}`, `{1}`.., `{org}`, `{project}`, `{owner}`, `{repo}` placeholders.
/// Returns `None` if a required workspace placeholder is referenced but not configured.
fn expand_url_template(
    template: &str,
    caps: &Captures<'_>,
    ctx: &WorkspaceLinkContext,
) -> Option<String> {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;

    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            out.push('{');
            rest = after_open;
            continue;
        };
        let key = &after_open[..close];
        match key {
            "org" => out.push_str(ctx.azure_org.as_deref()?),
            "project" => out.push_str(ctx.azure_project.as_deref()?),
            "owner" => out.push_str(ctx.git_owner.as_deref()?),
            "repo" => out.push_str(ctx.git_repo.as_deref()?),
            digits if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) => {
                let idx = digits.parse::<usize>().ok()?;
                let val = caps.get(idx).map(|m| m.as_str()).unwrap_or("");
                out.push_str(val);
            }
            _ => {
                // Unknown placeholder: preserve literally.
                out.push('{');
                out.push_str(key);
                out.push('}');
            }
        }
        rest = &after_open[close + 1..];
    }

    out.push_str(rest);
    if out.trim().is_empty() {
        None
    } else {
        Some(out)
    }
}

fn url_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"https?://[^\s<>"'`{}\[\]|\\^]+"#).expect("valid url regex"))
}

fn wikilink_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[\[([^\[\]\r\n]+)\]\]").expect("valid wikilink regex"))
}

fn azure_ab_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\bAB#(\d+)\b").expect("valid azure regex"))
}

fn github_qualified_issue_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"([A-Za-z0-9](?:[A-Za-z0-9-]{0,38}))/([A-Za-z0-9._-]+)#(\d+)\b")
            .expect("valid github qualified issue regex")
    })
}

fn github_short_issue_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"#(\d+)").expect("valid github short issue regex"))
}

/// Trim trailing sentence punctuation from a matched URL while keeping balanced parentheses.
fn trim_url_trailing_punctuation(raw: &str) -> usize {
    let mut end = raw.len();
    loop {
        let slice = &raw[..end];
        let Some(last) = slice.chars().next_back() else {
            break;
        };
        let strip = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' => true,
            ')' => {
                let opens = slice.chars().filter(|&c| c == '(').count();
                let closes = slice.chars().filter(|&c| c == ')').count();
                closes > opens
            }
            _ => false,
        };
        if strip {
            end -= last.len_utf8();
        } else {
            break;
        }
    }
    end
}

/// Scan `line` for file path tokens suitable for automatic highlighting and click navigation.
fn scan_file_path_candidates(line: &str) -> Vec<(Range<usize>, ParsedPathLink)> {
    let mut out = Vec::new();
    let mut idx = 0usize;
    let bytes = line.as_bytes();

    while idx < bytes.len() {
        // Advance past delimiters
        let Some(ch) = line[idx..].chars().next() else {
            break;
        };
        if is_token_delimiter(ch) {
            idx += ch.len_utf8();
            continue;
        }

        let tok_start = idx;
        while idx < bytes.len() {
            let Some(c) = line[idx..].chars().next() else {
                break;
            };
            if is_token_delimiter(c) {
                break;
            }
            idx += c.len_utf8();
        }
        let tok_end = idx;
        let raw_token = &line[tok_start..tok_end];

        // Compute the inner trimmed slice so the underline matches the path itself, not quotes/commas.
        let (inner_start_rel, inner_end_rel) = trim_path_token_bounds(raw_token);
        if inner_start_rel >= inner_end_rel {
            continue;
        }
        let inner = &raw_token[inner_start_rel..inner_end_rel];
        let Some(parsed) = parse_path_link_token(inner) else {
            continue;
        };

        // For automatic link detection/underlining, require a strong file signal to avoid
        // false positives on version numbers (`v0.2.0`), durations (`1.4s`), or decimals (`3.14`).
        if !is_strong_auto_file_link(&parsed) {
            continue;
        }

        out.push((
            (tok_start + inner_start_rel)..(tok_start + inner_end_rel),
            parsed,
        ));
    }

    out
}

fn is_strong_auto_file_link(parsed: &ParsedPathLink) -> bool {
    let p = parsed.raw_path.as_str();
    let has_sep = p.contains('/') || p.contains('\\');
    let has_known_ext = p
        .rsplit_once('.')
        .map(|(stem, ext)| {
            !stem.is_empty()
                && !stem.ends_with('/')
                && !stem.ends_with('\\')
                && is_known_file_extension(ext)
        })
        .unwrap_or(false);

    if parsed.line.is_some() {
        // `foo.rs:42` or `src/main.rs:42` or `Makefile:10`
        return has_sep || has_known_ext || is_known_bare_filename(p);
    }

    // Without `:line`, require either a path separator with a valid filename/ext or a known filename/ext.
    if has_sep {
        // Avoid matching pure dates/ratios like `10/12` or `1/2`
        return has_known_ext
            || p.starts_with("./")
            || p.starts_with("../")
            || p.starts_with("~/")
            || p.starts_with('/')
            || (p.len() >= 3 && p.as_bytes()[1] == b':' && p.as_bytes()[2] == b'\\')
            || p.rsplit(['/', '\\'])
                .next()
                .is_some_and(is_known_bare_filename);
    }

    has_known_ext || is_known_bare_filename(p)
}

fn is_known_bare_filename(name: &str) -> bool {
    matches!(
        name,
        "Makefile" | "Dockerfile" | "Cargo.toml" | "Cargo.lock" | "README" | "LICENSE"
    )
}

fn is_known_file_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "rs" | "toml"
            | "json"
            | "jsonc"
            | "md"
            | "markdown"
            | "txt"
            | "js"
            | "mjs"
            | "cjs"
            | "jsx"
            | "ts"
            | "mts"
            | "cts"
            | "tsx"
            | "py"
            | "pyi"
            | "sh"
            | "bash"
            | "zsh"
            | "ps1"
            | "yml"
            | "yaml"
            | "html"
            | "htm"
            | "css"
            | "scss"
            | "sass"
            | "xml"
            | "svg"
            | "c"
            | "h"
            | "cpp"
            | "cc"
            | "cxx"
            | "hpp"
            | "go"
            | "java"
            | "kt"
            | "cs"
            | "rb"
            | "php"
            | "sql"
            | "lua"
            | "ini"
            | "cfg"
            | "conf"
            | "env"
            | "diff"
            | "patch"
            | "bat"
            | "cmd"
            | "log"
            | "lock"
            | "zig"
            | "vue"
            | "svelte"
    )
}

fn trim_path_token_bounds(raw_token: &str) -> (usize, usize) {
    let is_trim_start = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | '!'
            )
    };
    let is_trim_end = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\'' | '`' | '[' | ']' | '<' | '>' | ',' | ';' | '!' | ':'
            )
    };

    let mut start = 0usize;
    let mut end = raw_token.len();

    while start < end {
        let Some(c) = raw_token[start..end].chars().next() else {
            break;
        };
        if is_trim_start(c) {
            start += c.len_utf8();
        } else {
            break;
        }
    }

    while end > start {
        let Some(c) = raw_token[start..end].chars().next_back() else {
            break;
        };
        if is_trim_end(c) {
            end -= c.len_utf8();
        } else if c == ')' {
            // Keep closing paren if it's part of `path(line)` or `path(line,col)`.
            let slice = &raw_token[start..end];
            if slice.contains('(') {
                break;
            }
            end -= 1;
        } else {
            break;
        }
    }

    (start, end)
}

/// Extract a file path token under character column `col_char` of a terminal line.
pub fn extract_path_link_at_col(line: &str, col_char: usize) -> Option<ParsedPathLink> {
    let chars: Vec<char> = line.chars().collect();
    if chars.is_empty() {
        return None;
    }
    let idx = col_char.min(chars.len().saturating_sub(1));
    if is_token_delimiter(chars[idx]) {
        return None;
    }

    let mut start = idx;
    while start > 0 && !is_token_delimiter(chars[start - 1]) {
        start -= 1;
    }
    let mut end = idx + 1;
    while end < chars.len() && !is_token_delimiter(chars[end]) {
        end += 1;
    }

    let token: String = chars[start..end].iter().collect();
    parse_path_link_token(&token)
}

fn is_token_delimiter(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '"' | '\'' | '`' | '<' | '>' | '[' | ']' | '{' | '}' | ';'
        )
}

/// Parse a standalone token such as `src/main.rs:42:10`, `apps/orbit/src/app.rs(42,5)`,
/// `C:\work\main.rs:12`, or `Cargo.toml` into a [`ParsedPathLink`].
pub fn parse_path_link_token(raw_token: &str) -> Option<ParsedPathLink> {
    let trimmed = raw_token.trim_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | '!'
            )
    });
    // Also strip trailing bare colon (e.g. `src/main.rs:` in grep/compiler output)
    let trimmed = trimmed.trim_end_matches(':');
    if trimmed.is_empty() {
        return None;
    }

    // Ignore URLs like https://... or http://...
    if trimmed.contains("://") {
        return None;
    }

    // Handle `path(line)` or `path(line,col)` (MSVC / TypeScript / C#)
    if let Some(open_paren) = trimmed.rfind('(') {
        let suffix = &trimmed[open_paren + 1..];
        let path_part = &trimmed[..open_paren];
        if !path_part.is_empty() && !suffix.is_empty() {
            let nums: Vec<&str> = suffix.split(',').collect();
            if (1..=2).contains(&nums.len())
                && nums
                    .iter()
                    .all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            {
                let line = nums[0].parse::<usize>().ok().filter(|&n| n > 0);
                let col = nums
                    .get(1)
                    .and_then(|n| n.parse::<usize>().ok())
                    .filter(|&n| n > 0);
                if line.is_some() && looks_like_file_path(path_part) {
                    return Some(ParsedPathLink {
                        raw_path: path_part.to_string(),
                        line,
                        col,
                    });
                }
            }
        }
    }

    // Split trailing `:line` and optional `:col` without breaking Windows drive letters (`C:\...`).
    let mut base = trimmed;
    let mut trailing_nums: Vec<usize> = Vec::new();
    for _ in 0..2 {
        let Some((left, right)) = base.rsplit_once(':') else {
            break;
        };
        if !right.is_empty() && right.chars().all(|c| c.is_ascii_digit()) {
            // Avoid stripping when `left` is a single Windows drive letter like `C`
            if left.len() == 1 && left.chars().all(|c| c.is_ascii_alphabetic()) {
                break;
            }
            if let Ok(num) = right.parse::<usize>() {
                if num > 0 {
                    trailing_nums.push(num);
                    base = left;
                    continue;
                }
            }
        }
        break;
    }

    let (line, col) = match trailing_nums.as_slice() {
        [l] => (Some(*l), None),
        [c, l] => (Some(*l), Some(*c)),
        _ => (None, None),
    };

    if !looks_like_file_path(base) {
        return None;
    }

    Some(ParsedPathLink {
        raw_path: base.to_string(),
        line,
        col,
    })
}

fn looks_like_file_path(s: &str) -> bool {
    if s.is_empty() || s.len() > 512 {
        return false;
    }
    if s.starts_with("http://") || s.starts_with("https://") {
        return false;
    }
    if !s.chars().any(|c| c.is_alphanumeric()) {
        return false;
    }
    s.contains('/')
        || s.contains('\\')
        || s.starts_with("~/")
        || s.contains('.')
        || matches!(s, "Makefile" | "Dockerfile" | "LICENSE" | "README")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_ctx() -> WorkspaceLinkContext {
        WorkspaceLinkContext {
            azure_org: Some("andritz".to_string()),
            azure_project: Some("platform".to_string()),
            git_owner: Some("cpracideli".to_string()),
            git_repo: Some("orbit".to_string()),
        }
    }

    #[test]
    fn parses_github_and_generic_git_remotes() {
        let https = parse_git_remote_url("https://github.com/cpracideli/orbit.git").unwrap();
        assert_eq!(https.host, "github.com");
        assert_eq!(https.owner, "cpracideli");
        assert_eq!(https.repo, "orbit");
        assert_eq!(https.web_url, "https://github.com/cpracideli/orbit");
        assert!(https.is_github());

        let https_no_git = parse_git_remote_url("https://github.com/cpracideli/orbit").unwrap();
        assert_eq!(https_no_git, https);

        let ssh = parse_git_remote_url("git@github.com:cpracideli/orbit.git").unwrap();
        assert_eq!(ssh, https);

        let ssh_url = parse_git_remote_url("ssh://git@github.com/cpracideli/orbit.git").unwrap();
        assert_eq!(ssh_url, https);

        let gitlab = parse_git_remote_url("git@gitlab.com:group/sub/project.git").unwrap();
        assert_eq!(gitlab.host, "gitlab.com");
        assert_eq!(gitlab.owner, "sub");
        assert_eq!(gitlab.repo, "project");
        assert!(!gitlab.is_github());

        assert!(parse_git_remote_url("").is_none());
        assert!(parse_git_remote_url("not-a-url").is_none());
    }

    #[test]
    fn suggests_github_project_links_from_remote() {
        let remote = parse_git_remote_url("git@github.com:cpracideli/orbit.git").unwrap();
        let links = suggested_github_links(&remote);
        assert_eq!(links.len(), 4);
        assert_eq!(links[0].url, "https://github.com/cpracideli/orbit");
        assert_eq!(links[1].url, "https://github.com/cpracideli/orbit/issues");
        assert_eq!(links[2].url, "https://github.com/cpracideli/orbit/pulls");
        assert_eq!(links[3].url, "https://github.com/cpracideli/orbit/actions");
    }

    #[test]
    fn detects_builtin_urls_and_strips_trailing_punctuation() {
        let detector = LinkDetector::default();
        let line = "Docs em (https://example.com/path_(1)), e http://localhost:3000/api.";
        let links = detector.detect_in_line(line, &WorkspaceLinkContext::default());

        assert_eq!(links.len(), 2);
        assert_eq!(
            links[0].target,
            LinkTarget::Url("https://example.com/path_(1)".to_string())
        );
        assert_eq!(
            &line[links[0].byte_range.clone()],
            "https://example.com/path_(1)"
        );
        assert_eq!(
            links[1].target,
            LinkTarget::Url("http://localhost:3000/api".to_string())
        );
    }

    #[test]
    fn detects_azure_devops_ab_links_when_configured() {
        let detector = LinkDetector::default();
        let line = "Fix AB#1234 and AB#99";
        let links = detector.detect_in_line(line, &sample_ctx());
        assert_eq!(links.len(), 2);
        assert_eq!(
            links[0].target,
            LinkTarget::Url(
                "https://dev.azure.com/andritz/platform/_workitems/edit/1234".to_string()
            )
        );
        assert_eq!(
            links[1].target,
            LinkTarget::Url(
                "https://dev.azure.com/andritz/platform/_workitems/edit/99".to_string()
            )
        );

        // Without org/project configured, AB#1234 does not produce an invalid URL or #1234 match
        let empty = detector.detect_in_line(line, &WorkspaceLinkContext::default());
        assert!(empty.is_empty());
    }

    #[test]
    fn detects_github_local_and_qualified_issues() {
        let detector = LinkDetector::default();
        let line = "Closes #42 and see iced-rs/iced#1234 (ignore #fff and foo#99)";
        let links = detector.detect_in_line(line, &sample_ctx());

        assert_eq!(links.len(), 2);
        assert_eq!(
            links[0].target,
            LinkTarget::Url("https://github.com/cpracideli/orbit/issues/42".to_string())
        );
        assert_eq!(
            links[1].target,
            LinkTarget::Url("https://github.com/iced-rs/iced/issues/1234".to_string())
        );
    }

    #[test]
    fn detects_wikilinks_and_file_paths() {
        let detector = LinkDetector::default();
        let line = "Veja [[Arquitetura|Resumo]] e apps/orbit/src/app.rs:42:10";
        let links = detector.detect_in_line(line, &WorkspaceLinkContext::default());

        assert_eq!(links.len(), 2);
        assert_eq!(links[0].target, LinkTarget::Note("Arquitetura".to_string()));
        assert_eq!(
            links[1].target,
            LinkTarget::File {
                raw_path: "apps/orbit/src/app.rs".to_string(),
                line: Some(42),
                col: Some(10),
            }
        );
    }

    #[test]
    fn avoids_false_positive_file_links_on_versions_and_numbers() {
        let detector = LinkDetector::default();
        let line = "Orbit v0.2.0 finished in 1.4s (ratio 3/4, score 99.5)";
        let links = detector.detect_in_line(line, &WorkspaceLinkContext::default());
        assert!(links.is_empty(), "unexpected links: {links:?}");
    }

    #[test]
    fn custom_toml_rules_expand_placeholders_and_respect_precedence() {
        let toml_src = r#"
[[rules]]
name = "Jira"
pattern = '\b([A-Z]{2,6}-\d+)\b'
url = "https://jira.example.com/browse/{1}?repo={owner}/{repo}&org={org}&p={project}"

[[rules]]
name = "Custom PR"
pattern = '\bPR#(\d+)\b'
url = "https://example.com/{0}/id/{1}"
"#;
        let cfg: LinksConfigFile = toml::from_str(toml_src).unwrap();
        let (detector, warnings) = LinkDetector::from_config(&cfg);
        assert!(warnings.is_empty());

        let line = "Ticket ORB-123 e PR#77 e https://jira.example.com/browse/ORB-999";
        let links = detector.detect_in_line(line, &sample_ctx());

        assert_eq!(links.len(), 3);
        assert_eq!(
            links[0].target,
            LinkTarget::Url(
                "https://jira.example.com/browse/ORB-123?repo=cpracideli/orbit&org=andritz&p=platform"
                    .to_string()
            )
        );
        assert_eq!(
            links[1].target,
            LinkTarget::Url("https://example.com/PR#77/id/77".to_string())
        );
        // Full URL wins over inner ORB-999 custom rule
        assert_eq!(
            links[2].target,
            LinkTarget::Url("https://jira.example.com/browse/ORB-999".to_string())
        );
    }

    #[test]
    fn url_takes_precedence_over_embedded_issue_or_file_path() {
        let detector = LinkDetector::default();
        let line = "Link: https://github.com/cpracideli/orbit/blob/main/src/app.rs#L10 e #7";
        let links = detector.detect_in_line(line, &sample_ctx());
        assert_eq!(links.len(), 2);
        assert_eq!(
            links[0].target,
            LinkTarget::Url(
                "https://github.com/cpracideli/orbit/blob/main/src/app.rs#L10".to_string()
            )
        );
        assert_eq!(
            links[1].target,
            LinkTarget::Url("https://github.com/cpracideli/orbit/issues/7".to_string())
        );
    }

    #[test]
    fn detect_at_char_col_handles_multibyte_utf8_prefix() {
        let detector = LinkDetector::default();
        let line = "Atenção: #42 pronto";
        // "Atenção: " has 9 chars (bytes > 9)
        let hit = detector
            .detect_at_char_col(line, 9, &sample_ctx())
            .expect("should hit #42 at char col 9");
        assert_eq!(hit.char_range, 9..12);
        assert_eq!(
            hit.target,
            LinkTarget::Url("https://github.com/cpracideli/orbit/issues/42".to_string())
        );
        assert!(detector
            .detect_at_char_col(line, 0, &sample_ctx())
            .is_none());
    }

    #[test]
    fn seeds_links_toml_without_overwriting_existing_file() {
        let dir = std::env::temp_dir().join(format!("orbit-links-test-{}", Uuid::new_v4()));
        let path = dir.join(LINKS_FILE_NAME);

        let created = seed_links_config_if_missing(&path).unwrap();
        assert!(created);
        assert!(path.is_file());

        // Second call does not overwrite
        fs::write(
            &path,
            "[[rules]]\nname = \"X\"\npattern = 'X(\\d+)'\nurl = \"https://x/{1}\"\n",
        )
        .unwrap();
        let created_again = seed_links_config_if_missing(&path).unwrap();
        assert!(!created_again);

        let (detector, warnings) = LinkDetector::load_or_seed(&path);
        assert!(warnings.is_empty());
        assert_eq!(detector.custom_rules().len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }
}
