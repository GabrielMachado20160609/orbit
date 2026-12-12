use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use chrono::NaiveDate;

/// Internal URI scheme used to turn `[[wikilinks]]` into clickable Markdown links
/// inside Iced's `markdown::view` widget.
pub const ORBIT_NOTE_SCHEME: &str = "orbit-note";

const MAX_NOTE_BYTES: u64 = 2 * 1024 * 1024;
const IGNORED_DIRS: &[&str] = &[".git", ".obsidian", ".trash", "node_modules", "target"];

/// Parsed Obsidian-style `[[wikilink]]` supporting `[[note]]`, `[[note|alias]]`,
/// `[[note#section]]`, and `[[note#section|alias]]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiLink {
    pub raw: String,
    pub target: String,
    pub heading: Option<String>,
    pub alias: Option<String>,
}

impl WikiLink {
    /// Text shown to the reader when rendering this wikilink.
    pub fn display_label(&self) -> String {
        if let Some(alias) = self.alias.as_deref().filter(|s| !s.is_empty()) {
            return alias.to_string();
        }
        match self.heading.as_deref().filter(|s| !s.is_empty()) {
            Some(heading) if !self.target.is_empty() => format!("{}#{}", self.target, heading),
            Some(heading) => format!("#{heading}"),
            None => self.target.clone(),
        }
    }

    /// Encoded `orbit-note://` URL that carries both `target` and optional `heading`.
    pub fn to_orbit_url(&self) -> String {
        let mut combined = self.target.clone();
        if let Some(heading) = self.heading.as_deref().filter(|s| !s.is_empty()) {
            combined.push('#');
            combined.push_str(heading);
        }
        format!(
            "{ORBIT_NOTE_SCHEME}://open?target={}",
            percent_encode(&combined)
        )
    }
}

/// Indexed metadata for a Markdown note inside a configured Obsidian vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteMeta {
    pub vault_index: usize,
    pub vault_root: PathBuf,
    pub path: PathBuf,
    /// Relative path inside `vault_root` using forward slashes (e.g. `Projects/orbit.md`).
    pub relative_path: String,
    /// File name without the `.md` extension.
    pub stem: String,
    /// First Markdown H1 heading if present, otherwise `stem`.
    pub title: String,
    /// Sorted, deduplicated lowercase tags without leading `#`.
    pub tags: Vec<String>,
    pub outgoing_links: Vec<WikiLink>,
    /// Lowercased searchable content (body + title + relative path).
    /// Corpo em minúsculas e sem acentos, para a busca.
    search_body_lower: String,
}

impl NoteMeta {
    /// Relative path without the trailing `.md` extension (normalized to `/`).
    pub fn relative_stem(&self) -> &str {
        strip_md_extension(&self.relative_path)
    }
}

/// Incoming link pointing to a target note from another note in the vault index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backlink {
    pub source_path: PathBuf,
    pub source_title: String,
    pub source_relative_path: String,
    pub heading: Option<String>,
    pub context: String,
}

/// In-memory index of one or more Obsidian vaults.
#[derive(Debug, Clone, Default)]
pub struct VaultIndex {
    vaults: Vec<PathBuf>,
    notes: Vec<NoteMeta>,
    tags: Vec<(String, usize)>,
    backlinks: HashMap<PathBuf, Vec<Backlink>>,
}

impl VaultIndex {
    /// Scan all configured vault directories recursively for `.md` notes, extracting
    /// tags, frontmatter, wikilinks and resolved backlinks.
    pub fn scan(vaults: &[PathBuf]) -> Self {
        let mut normalized_vaults = Vec::with_capacity(vaults.len());
        let mut notes = Vec::new();
        let mut raw_outgoing_lines: Vec<(usize, Vec<(WikiLink, String)>)> = Vec::new();

        for (vault_index, raw_vault) in vaults.iter().enumerate() {
            let vault_root = canonicalize_or_clone(raw_vault);
            normalized_vaults.push(vault_root.clone());
            if !vault_root.is_dir() {
                continue;
            }
            let mut files = Vec::new();
            collect_markdown_files(&vault_root, &mut files);
            for file_path in files {
                let Ok(meta) = fs::metadata(&file_path) else {
                    continue;
                };
                if meta.len() > MAX_NOTE_BYTES {
                    continue;
                }
                let Ok(content) = fs::read_to_string(&file_path) else {
                    continue;
                };
                let canonical_file = canonicalize_or_clone(&file_path);
                let relative_path = canonical_file
                    .strip_prefix(&vault_root)
                    .or_else(|_| file_path.strip_prefix(raw_vault))
                    .map(normalize_relative_path)
                    .unwrap_or_else(|_| {
                        file_path
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default()
                    });
                let stem = canonical_file
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| strip_md_extension(&relative_path).to_string());
                let (_, body) = extract_frontmatter_and_body(&content);
                let title = extract_title(body).unwrap_or_else(|| stem.clone());
                let tags = extract_tags(&content);
                let links_with_ctx = extract_wikilinks_with_context(&content);
                let outgoing_links: Vec<WikiLink> =
                    links_with_ctx.iter().map(|(l, _)| l.clone()).collect();
                let search_body_lower = crate::text_fold::fold(&content);

                let note_idx = notes.len();
                notes.push(NoteMeta {
                    vault_index,
                    vault_root: vault_root.clone(),
                    path: canonical_file,
                    relative_path,
                    stem,
                    title,
                    tags,
                    outgoing_links,
                    search_body_lower,
                });
                raw_outgoing_lines.push((note_idx, links_with_ctx));
            }
        }

        // Deterministic sort: relative_path case-insensitive, then vault_index.
        let mut order: Vec<usize> = (0..notes.len()).collect();
        order.sort_by(|&a, &b| {
            notes[a]
                .relative_path
                .to_lowercase()
                .cmp(&notes[b].relative_path.to_lowercase())
                .then_with(|| notes[a].vault_index.cmp(&notes[b].vault_index))
        });

        let mut sorted_notes = Vec::with_capacity(notes.len());
        let mut old_to_new = vec![0usize; notes.len()];
        let mut opt_notes: Vec<Option<NoteMeta>> = notes.into_iter().map(Some).collect();
        for (new_idx, old_idx) in order.into_iter().enumerate() {
            old_to_new[old_idx] = new_idx;
            if let Some(note) = opt_notes[old_idx].take() {
                sorted_notes.push(note);
            }
        }

        let mut tag_counts: BTreeMap<String, usize> = BTreeMap::new();
        for note in &sorted_notes {
            for tag in &note.tags {
                *tag_counts.entry(tag.clone()).or_insert(0) += 1;
            }
        }
        let tags: Vec<(String, usize)> = tag_counts.into_iter().collect();

        let mut index = Self {
            vaults: normalized_vaults,
            notes: sorted_notes,
            tags,
            backlinks: HashMap::new(),
        };

        // Resolve backlinks using the sorted notes table.
        let mut backlinks: HashMap<PathBuf, Vec<Backlink>> = HashMap::new();
        for (old_idx, links_with_ctx) in raw_outgoing_lines {
            let src_idx = old_to_new[old_idx];
            let src = &index.notes[src_idx];
            let mut seen_targets: BTreeSet<(PathBuf, Option<String>)> = BTreeSet::new();
            for (link, context) in links_with_ctx {
                if link.target.is_empty() {
                    continue;
                }
                if let Some(target_note) = index.resolve_wikilink(&link.target) {
                    if target_note.path == src.path {
                        continue;
                    }
                    let dedup_key = (target_note.path.clone(), link.heading.clone());
                    if !seen_targets.insert(dedup_key) {
                        continue;
                    }
                    backlinks
                        .entry(target_note.path.clone())
                        .or_default()
                        .push(Backlink {
                            source_path: src.path.clone(),
                            source_title: src.title.clone(),
                            source_relative_path: src.relative_path.clone(),
                            heading: link.heading.clone(),
                            context,
                        });
                }
            }
        }
        for list in backlinks.values_mut() {
            list.sort_by(|a, b| {
                a.source_relative_path
                    .to_lowercase()
                    .cmp(&b.source_relative_path.to_lowercase())
            });
        }
        index.backlinks = backlinks;
        index
    }

    pub fn vaults(&self) -> &[PathBuf] {
        &self.vaults
    }

    pub fn primary_vault(&self) -> Option<&Path> {
        self.vaults.first().map(PathBuf::as_path)
    }

    pub fn notes(&self) -> &[NoteMeta] {
        &self.notes
    }

    pub fn tags(&self) -> &[(String, usize)] {
        &self.tags
    }

    pub fn note_by_path(&self, path: &Path) -> Option<&NoteMeta> {
        let canonical = canonicalize_or_clone(path);
        self.notes
            .iter()
            .find(|n| paths_equal(&n.path, &canonical) || paths_equal(&n.path, path))
    }

    pub fn backlinks_for(&self, note_path: &Path) -> &[Backlink] {
        let canonical = canonicalize_or_clone(note_path);
        self.backlinks
            .get(&canonical)
            .or_else(|| self.backlinks.get(note_path))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Resolve an Obsidian wikilink target (e.g. `Arquitetura`, `Projects/Orbit`,
    /// `Arquitetura#Decisões`, `Arquitetura|Arch`) case-insensitively across all vaults.
    pub fn resolve_wikilink(&self, raw_target: &str) -> Option<&NoteMeta> {
        let (target_part, _heading) = split_wikilink_target_and_heading(raw_target);
        let normalized = normalize_link_target(&target_part);
        if normalized.is_empty() {
            return None;
        }
        let target_lower = normalized.to_lowercase();

        // 1. Exact relative path match (without .md), case-insensitive.
        if let Some(found) = self
            .notes
            .iter()
            .filter(|n| n.relative_stem().to_lowercase() == target_lower)
            .min_by_key(|n| (n.vault_index, n.relative_path.len()))
        {
            return Some(found);
        }

        // 2. File stem match (case-insensitive), preferring primary vault and shortest path.
        if !target_lower.contains('/') {
            if let Some(found) = self
                .notes
                .iter()
                .filter(|n| n.stem.to_lowercase() == target_lower)
                .min_by_key(|n| (n.vault_index, n.relative_path.len()))
            {
                return Some(found);
            }
        } else if let Some(found) = self
            .notes
            .iter()
            .filter(|n| {
                let rel_lower = n.relative_stem().to_lowercase();
                rel_lower.ends_with(&format!("/{target_lower}"))
            })
            .min_by_key(|n| (n.vault_index, n.relative_path.len()))
        {
            return Some(found);
        }

        None
    }

    /// Search notes by name, title, relative path, tags and content, with optional tag filter.
    ///
    /// Ignora acentos e maiúsculas. Cada palavra da busca precisa aparecer em algum campo; a
    /// nota sobe quando as palavras estão no título ou no nome (exato, início, início de
    /// palavra), depois no caminho e nas tags, e por fim no corpo (mais vezes, mais pontos).
    pub fn search(&self, query: &str, tag_filter: Option<&str>) -> Vec<&NoteMeta> {
        let query_folded = crate::text_fold::fold(query.trim());
        let tokens: Vec<&str> = query_folded.split_whitespace().collect();
        let normalized_tag = tag_filter
            .map(|t| t.trim().trim_start_matches('#').to_lowercase())
            .filter(|t| !t.is_empty());

        let mut scored: Vec<(i64, &NoteMeta)> = self
            .notes
            .iter()
            .filter(|note| {
                if let Some(ref tag) = normalized_tag {
                    if !note.tags.iter().any(|t| t == tag) {
                        return false;
                    }
                }
                true
            })
            .filter_map(|note| {
                if tokens.is_empty() {
                    return Some((0, note));
                }
                note_score(note, &query_folded, &tokens).map(|score| (score, note))
            })
            .collect();

        scored.sort_by(|(score_a, a), (score_b, b)| {
            score_b.cmp(score_a).then_with(|| {
                a.relative_path
                    .to_lowercase()
                    .cmp(&b.relative_path.to_lowercase())
            })
        });

        scored.into_iter().map(|(_, note)| note).collect()
    }
}

/// Pontuação de relevância de uma nota; `None` se alguma palavra da busca não aparece.
fn note_score(note: &NoteMeta, query: &str, tokens: &[&str]) -> Option<i64> {
    use crate::text_fold::{fold, starts_word};
    let stem = fold(&note.stem);
    let title = fold(&note.title);
    let rel = fold(&note.relative_path);
    let mut score: i64 = 0;
    if stem == query || title == query {
        score += 1_000;
    } else if stem.starts_with(query) || title.starts_with(query) {
        score += 400;
    }
    for token in tokens {
        let in_name = |f: &str| {
            if starts_word(f, token) {
                Some(120)
            } else if f.contains(token) {
                Some(70)
            } else {
                None
            }
        };
        let token_score = in_name(&title)
            .max(in_name(&stem))
            .or_else(|| {
                (rel.contains(token) || note.tags.iter().any(|t| fold(t).contains(token)))
                    .then_some(40)
            })
            .or_else(|| {
                let hits = note.search_body_lower.matches(token).take(10).count() as i64;
                (hits > 0).then(|| 8 + hits * 2)
            })?;
        score += token_score;
    }
    Some(score)
}

/// Split optional leading YAML frontmatter (`---\n...\n---`) from the Markdown body.
pub fn extract_frontmatter_and_body(content: &str) -> (Option<&str>, &str) {
    let trimmed_bom = content.strip_prefix('\u{feff}').unwrap_or(content);
    let after_open = if let Some(rest) = trimmed_bom.strip_prefix("---\r\n") {
        rest
    } else if let Some(rest) = trimmed_bom.strip_prefix("---\n") {
        rest
    } else {
        return (None, trimmed_bom);
    };

    let mut offset = 0usize;
    for line in after_open.split_inclusive('\n') {
        let clean = line.trim_end_matches(&['\r', '\n'][..]).trim();
        if clean == "---" || clean == "..." {
            let fm = &after_open[..offset];
            let body = &after_open[offset + line.len()..];
            return (Some(fm), body);
        }
        offset += line.len();
    }

    (None, trimmed_bom)
}

/// Extract normalized lowercase tags from both YAML frontmatter (`tags:`) and inline `#tags`.
pub fn extract_tags(content: &str) -> Vec<String> {
    let mut tags = BTreeSet::new();
    let (frontmatter, body) = extract_frontmatter_and_body(content);

    if let Some(fm) = frontmatter {
        extract_frontmatter_tags(fm, &mut tags);
    }
    extract_inline_tags(body, &mut tags);

    tags.into_iter().collect()
}

fn extract_frontmatter_tags(fm: &str, out: &mut BTreeSet<String>) {
    let mut in_tags_list = false;
    for raw_line in fm.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        if in_tags_list {
            if let Some(item) = trimmed.strip_prefix('-') {
                let value = item.trim();
                if !value.is_empty() {
                    push_normalized_tag(value, out);
                }
                continue;
            }
            // Non-list line ends the YAML sequence.
            in_tags_list = false;
        }

        if let Some((key, rest)) = raw_line.split_once(':') {
            let key_clean = key.trim().to_ascii_lowercase();
            if key_clean == "tags" || key_clean == "tag" {
                let value = rest.trim();
                if value.is_empty() {
                    in_tags_list = true;
                } else if value.starts_with('[') && value.ends_with(']') {
                    let inner = &value[1..value.len() - 1];
                    for part in inner.split(',') {
                        push_normalized_tag(part, out);
                    }
                } else {
                    for part in value.split([',', ' ']) {
                        push_normalized_tag(part, out);
                    }
                }
            }
        }
    }
}

fn extract_inline_tags(body: &str, out: &mut BTreeSet<String>) {
    let mut in_fence = false;
    for line in body.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }

        let chars: Vec<(usize, char)> = line.char_indices().collect();
        let mut i = 0;
        let mut in_inline_code = false;
        while i < chars.len() {
            let (byte_idx, ch) = chars[i];
            if ch == '`' {
                in_inline_code = !in_inline_code;
                i += 1;
                continue;
            }
            if in_inline_code {
                i += 1;
                continue;
            }

            if ch == '#' {
                let prev_ok = i == 0 || {
                    let prev = chars[i - 1].1;
                    prev.is_whitespace() || matches!(prev, '(' | '[' | '{' | ',' | ';')
                };
                if prev_ok && i + 1 < chars.len() {
                    let next = chars[i + 1].1;
                    if is_tag_start_char(next) {
                        let start = byte_idx + ch.len_utf8();
                        let mut j = i + 1;
                        let mut end = start;
                        while j < chars.len() && is_tag_char(chars[j].1) {
                            end = chars[j].0 + chars[j].1.len_utf8();
                            j += 1;
                        }
                        let candidate = &line[start..end];
                        if !is_pure_hex_or_digits(candidate) {
                            push_normalized_tag(candidate, out);
                        }
                        i = j;
                        continue;
                    }
                }
            }
            i += 1;
        }
    }
}

fn is_tag_start_char(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_tag_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '/')
}

fn is_pure_hex_or_digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

fn push_normalized_tag(raw: &str, out: &mut BTreeSet<String>) {
    let cleaned = raw
        .trim()
        .trim_matches(|c| matches!(c, '"' | '\'' | ',' | ';'))
        .trim_start_matches('#')
        .trim();
    if cleaned.is_empty() {
        return;
    }
    if cleaned.chars().all(is_tag_char) {
        out.insert(cleaned.to_lowercase());
    }
}

/// Parse the inner text of `[[...]]` into a [`WikiLink`].
pub fn parse_wikilink_inner(inner: &str) -> Option<WikiLink> {
    let trimmed = inner.trim();
    if trimmed.is_empty() || trimmed.contains('\n') || trimmed.contains('\r') {
        return None;
    }

    let (target_and_heading, alias) = match trimmed.split_once('|') {
        Some((lhs, rhs)) => {
            let alias_trimmed = rhs.trim();
            (
                lhs.trim(),
                (!alias_trimmed.is_empty()).then(|| alias_trimmed.to_string()),
            )
        }
        None => (trimmed, None),
    };

    let (target_raw, heading) = split_wikilink_target_and_heading(target_and_heading);
    let target = target_raw.trim().to_string();
    if target.is_empty() && heading.is_none() {
        return None;
    }

    Some(WikiLink {
        raw: format!("[[{trimmed}]]"),
        target,
        heading,
        alias,
    })
}

/// Split `note#section|alias` or `note#section` into `(note, Some(section))`.
pub fn split_wikilink_target_and_heading(raw: &str) -> (String, Option<String>) {
    let before_alias = raw.split('|').next().unwrap_or(raw).trim();
    match before_alias.split_once('#') {
        Some((note, heading)) => {
            let heading_trimmed = heading.trim();
            (
                note.trim().to_string(),
                (!heading_trimmed.is_empty()).then(|| heading_trimmed.to_string()),
            )
        }
        None => (before_alias.to_string(), None),
    }
}

/// Extract all `[[wikilinks]]` from a Markdown document (skipping fenced/inline code).
pub fn extract_wikilinks(content: &str) -> Vec<WikiLink> {
    extract_wikilinks_with_context(content)
        .into_iter()
        .map(|(link, _)| link)
        .collect()
}

fn extract_wikilinks_with_context(content: &str) -> Vec<(WikiLink, String)> {
    let (_, body) = extract_frontmatter_and_body(content);
    let mut results = Vec::new();
    let mut in_fence = false;

    for line in body.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }

        let context = truncate_context(line.trim(), 110);
        for (_, _, link) in find_wikilinks_in_line(line) {
            results.push((link, context.clone()));
        }
    }

    results
}

fn find_wikilinks_in_line(line: &str) -> Vec<(usize, usize, WikiLink)> {
    let mut found = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut in_inline_code = false;

    while i < bytes.len() {
        if bytes[i] == b'`' {
            in_inline_code = !in_inline_code;
            i += 1;
            continue;
        }
        if in_inline_code {
            i += 1;
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'[' && bytes[i + 1] == b'[' {
            let start = i;
            if let Some(rel_end) = line[i + 2..].find("]]") {
                let inner_start = i + 2;
                let inner_end = inner_start + rel_end;
                let inner = &line[inner_start..inner_end];
                if !inner.contains('[') && !inner.contains(']') {
                    if let Some(link) = parse_wikilink_inner(inner) {
                        found.push((start, inner_end + 2, link));
                        i = inner_end + 2;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }

    found
}

/// Prepare a vault Markdown note for rendering in Iced's `markdown::view`:
/// - Strips leading YAML frontmatter.
/// - Rewrites `[[wikilinks]]` (outside code blocks/inline code) into clickable
///   standard Markdown links using the `orbit-note://` scheme.
pub fn preprocess_markdown_for_render(content: &str) -> String {
    let (_, body) = extract_frontmatter_and_body(content);
    let mut out = String::with_capacity(body.len() + 64);
    let mut in_fence = false;

    for (line_idx, line) in body.lines().enumerate() {
        if line_idx > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            out.push_str(line);
            continue;
        }
        if in_fence {
            out.push_str(line);
            continue;
        }

        let links = find_wikilinks_in_line(line);
        if links.is_empty() {
            out.push_str(line);
            continue;
        }

        let mut cursor = 0usize;
        for (start, end, link) in links {
            out.push_str(&line[cursor..start]);
            let label = escape_markdown_link_label(&link.display_label());
            let url = link.to_orbit_url();
            out.push('[');
            out.push_str(&label);
            out.push_str("](");
            out.push_str(&url);
            out.push(')');
            cursor = end;
        }
        out.push_str(&line[cursor..]);
    }

    out
}

/// Decode an `orbit-note://open?target=...` URL emitted by Iced's markdown widget
/// back into `(note_target, optional_heading)`.
pub fn decode_orbit_note_url(url: &str) -> Option<(String, Option<String>)> {
    let rest = url.strip_prefix("orbit-note://")?;
    let query = rest.split_once('?')?.1;
    for pair in query.split('&') {
        if let Some((key, value)) = pair.split_once('=') {
            if key == "target" {
                let decoded = percent_decode(value)?;
                let (target, heading) = split_wikilink_target_and_heading(&decoded);
                return Some((target, heading));
            }
        }
    }
    None
}

/// Ensure the workspace's project note exists at `<primary_vault>/Projects/<workspace>.md`.
/// Returns `(path, created)`.
pub fn ensure_project_note(
    primary_vault: &Path,
    workspace_name: &str,
) -> io::Result<(PathBuf, bool)> {
    let safe_name = sanitize_note_filename(workspace_name, "Projeto");
    let projects_dir = primary_vault.join("Projects");
    fs::create_dir_all(&projects_dir)?;
    let path = projects_dir.join(format!("{safe_name}.md"));
    if path.is_file() {
        return Ok((canonicalize_or_clone(&path), false));
    }
    let heading = workspace_name.trim();
    let title = if heading.is_empty() {
        safe_name.as_str()
    } else {
        heading
    };
    let initial = format!("# {title}\n\n#project\n\n## Notas\n\n");
    fs::write(&path, initial)?;
    Ok((canonicalize_or_clone(&path), true))
}

/// Ensure the daily note for `date` exists at `<primary_vault>/Daily/YYYY-MM-DD.md`.
/// Returns `(path, created)`.
pub fn ensure_daily_note(primary_vault: &Path, date: NaiveDate) -> io::Result<(PathBuf, bool)> {
    let daily_dir = primary_vault.join("Daily");
    fs::create_dir_all(&daily_dir)?;
    let date_str = date.format("%Y-%m-%d").to_string();
    let path = daily_dir.join(format!("{date_str}.md"));
    if path.is_file() {
        return Ok((canonicalize_or_clone(&path), false));
    }
    let initial = format!("# {date_str}\n\n#daily\n\n## Tarefas\n\n- [ ] \n");
    fs::write(&path, initial)?;
    Ok((canonicalize_or_clone(&path), true))
}

/// Create a new Markdown note inside `primary_vault` from a user-entered name or relative path
/// (e.g. `Arquitetura` or `Ideias/Nova Feature`). Rejects path traversal and absolute paths.
pub fn create_note_in_vault(primary_vault: &Path, raw_name: &str) -> io::Result<PathBuf> {
    let trimmed = raw_name.trim().replace('\\', "/");
    let trimmed = trimmed.trim_matches('/');
    if trimmed.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Informe um nome para a nota",
        ));
    }

    let rel_with_ext = if trimmed.to_ascii_lowercase().ends_with(".md") {
        trimmed.to_string()
    } else {
        format!("{trimmed}.md")
    };

    let rel_path = Path::new(&rel_with_ext);
    if rel_path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Use um caminho relativo dentro do vault",
        ));
    }
    for comp in rel_path.components() {
        match comp {
            Component::Normal(_) => {}
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Caminho de nota inválido",
                ));
            }
        }
    }

    let full_path = primary_vault.join(rel_path);
    if let Some(parent) = full_path.parent() {
        fs::create_dir_all(parent)?;
    }

    if !full_path.exists() {
        let title = full_path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "Nova Nota".to_string());
        fs::write(&full_path, format!("# {title}\n\n"))?;
    }

    Ok(canonicalize_or_clone(&full_path))
}

fn sanitize_note_filename(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || ch.is_control() {
            out.push('-');
        } else {
            out.push(ch);
        }
    }
    let cleaned = out.trim().trim_matches('.').trim();
    if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned.to_string()
    }
}

fn collect_markdown_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if name_str.starts_with('.') || IGNORED_DIRS.contains(&name_str.as_ref()) {
                continue;
            }
            collect_markdown_files(&path, out);
        } else if file_type.is_file() && is_markdown_file(&path) {
            out.push(path);
        }
    }
}

fn is_markdown_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}

fn canonicalize_or_clone(path: &Path) -> PathBuf {
    dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

fn normalize_relative_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn strip_md_extension(s: &str) -> &str {
    let Some(split_at) = s.len().checked_sub(3) else {
        return s;
    };
    if s.get(split_at..)
        .is_some_and(|tail| tail.eq_ignore_ascii_case(".md"))
    {
        &s[..split_at]
    } else {
        s
    }
}

fn normalize_link_target(raw: &str) -> String {
    let cleaned = raw.trim().replace('\\', "/");
    let cleaned = cleaned.trim_start_matches("./").trim_matches('/');
    strip_md_extension(cleaned).trim().to_string()
}

fn extract_title(body: &str) -> Option<String> {
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("# ") {
            let title = rest.trim();
            if !title.is_empty() {
                return Some(title.to_string());
            }
        }
        break;
    }
    None
}

fn truncate_context(line: &str, max_chars: usize) -> String {
    let count = line.chars().count();
    if count <= max_chars {
        line.to_string()
    } else {
        let mut s: String = line.chars().take(max_chars.saturating_sub(1)).collect();
        s.push('…');
        s
    }
}

fn escape_markdown_link_label(label: &str) -> String {
    label.replace('[', "\\[").replace(']', "\\]")
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            b => {
                out.push('%');
                out.push_str(&format!("{b:02X}"));
            }
        }
    }
    out
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("orbit-notes-{prefix}-{}", Uuid::new_v4()));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn write(&self, rel: &str, content: &str) -> PathBuf {
            let full = self.path.join(rel);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(&full, content).unwrap();
            canonicalize_or_clone(&full)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn scans_multiple_vaults_and_ignores_hidden_dirs() {
        let vault1 = TempDir::new("v1");
        let vault2 = TempDir::new("v2");

        vault1.write("Arquitetura.md", "# Arquitetura Orbit\n\nDetalhes.");
        vault1.write(".obsidian/workspace.md", "# Ignorado");
        vault1.write(".git/HEAD.md", "# Ignorado");
        vault1.write("Projects/Orbit.md", "# Orbit\n\nVer [[arquitetura]].");
        vault2.write("Notas/Ideias.md", "# Ideias\n\n#brainstorm");

        let index = VaultIndex::scan(&[vault1.path.clone(), vault2.path.clone()]);
        assert_eq!(index.notes().len(), 3);
        let rels: Vec<&str> = index
            .notes()
            .iter()
            .map(|n| n.relative_path.as_str())
            .collect();
        assert_eq!(
            rels,
            vec!["Arquitetura.md", "Notas/Ideias.md", "Projects/Orbit.md"]
        );
    }

    #[test]
    fn resolves_wikilinks_case_insensitively_with_alias_and_heading() {
        let vault = TempDir::new("resolve");
        let arch = vault.write("Docs/Arquitetura.md", "# Arquitetura\n\n## Decisões\n");
        let orbit = vault.write(
            "Projects/Orbit.md",
            "Veja [[arquitetura|Arch]] e [[Docs/Arquitetura#Decisões]].",
        );

        let index = VaultIndex::scan(std::slice::from_ref(&vault.path));

        assert_eq!(
            index.resolve_wikilink("arquitetura").map(|n| &n.path),
            Some(&arch)
        );
        assert_eq!(
            index
                .resolve_wikilink("DOCS/ARQUITETURA#Decisões|Doc")
                .map(|n| &n.path),
            Some(&arch)
        );
        assert_eq!(
            index.resolve_wikilink("Arquitetura.md").map(|n| &n.path),
            Some(&arch)
        );
        assert!(index.resolve_wikilink("Inexistente").is_none());

        // Backlinks pointing to Arquitetura.md should include Orbit.md
        let backlinks = index.backlinks_for(&arch);
        assert_eq!(backlinks.len(), 2);
        assert!(backlinks.iter().all(|b| b.source_path == orbit));
        assert!(backlinks
            .iter()
            .any(|b| b.heading.as_deref() == Some("Decisões")));
    }

    #[test]
    fn extracts_frontmatter_and_inline_tags_ignoring_code_blocks() {
        let content = "\
---
title: Teste
tags:
  - Rust
  - orbit/fase2
---
# Heading Principal

Texto com #Backend e #ui-ux.
Não é tag: `#dentro-inline` nem heading nem #12345.

```rust
// #codigo-ignorado
let x = 1;
```
";
        let tags = extract_tags(content);
        assert_eq!(tags, vec!["backend", "orbit/fase2", "rust", "ui-ux"]);

        let inline_array_fm = "---\ntags: [Alpha, beta, #Gamma]\n---\nCorpo #delta\n";
        assert_eq!(
            extract_tags(inline_array_fm),
            vec!["alpha", "beta", "delta", "gamma"]
        );
    }

    #[test]
    fn search_ignores_accents_and_ranks_by_relevance() {
        let vault = TempDir::new("search-rank");
        vault.write(
            "Reunião de equipe.md",
            "# Reunião de equipe\n\nPauta da semana.",
        );
        vault.write(
            "Notas.md",
            "# Notas\n\nDepois da reuniao, revisar a pauta. Reunião longa.",
        );
        vault.write("Planejamento.md", "# Planejamento\n\nNada aqui.");
        vault.write("Ações.md", "# Ações do trimestre\n\nLista.");
        let index = VaultIndex::scan(std::slice::from_ref(&vault.path));

        let hits: Vec<&str> = index
            .search("reuniao", None)
            .iter()
            .map(|n| n.stem.as_str())
            .collect();
        assert_eq!(hits, vec!["Reunião de equipe", "Notas"]);
        // Todas as palavras precisam aparecer; a ordem delas não importa.
        let hits: Vec<&str> = index
            .search("pauta REUNIÃO", None)
            .iter()
            .map(|n| n.stem.as_str())
            .collect();
        assert_eq!(hits, vec!["Reunião de equipe", "Notas"]);
        assert_eq!(index.search("acoes", None)[0].stem, "Ações");
        assert!(index.search("reuniao planejamento", None).is_empty());
    }

    #[test]
    fn searches_by_title_content_and_tag_filter() {
        let vault = TempDir::new("search");
        vault.write("Alpha.md", "# Alpha\n\n#rust\nTexto sobre compilação.");
        vault.write("Beta.md", "# Beta\n\n#design\nFala sobre alpha no corpo.");
        vault.write("Gamma.md", "# Gamma\n\n#rust\nSem correspondência.");

        let index = VaultIndex::scan(std::slice::from_ref(&vault.path));

        // Searching "alpha" puts title match before body match.
        let hits = index.search("alpha", None);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].stem, "Alpha");
        assert_eq!(hits[1].stem, "Beta");

        // Filtering by tag #rust + query "alpha" narrows to Alpha only.
        let filtered = index.search("alpha", Some("rust"));
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].stem, "Alpha");

        // Tag counts
        assert!(index.tags().contains(&("rust".to_string(), 2)));
        assert!(index.tags().contains(&("design".to_string(), 1)));
    }

    #[test]
    fn preprocesses_wikilinks_and_decodes_orbit_note_urls() {
        let src = "\
---
tags: [a]
---
# Nota

Link [[Arquitetura|Arch]], [[Roadmap#M11]], e `[[ignorado]]`.
";
        let rendered = preprocess_markdown_for_render(src);
        assert!(!rendered.contains("tags: [a]"));
        assert!(rendered.contains("[Arch](orbit-note://open?target=Arquitetura)"));
        assert!(rendered.contains("[Roadmap#M11](orbit-note://open?target=Roadmap%23M11)"));
        assert!(rendered.contains("`[[ignorado]]`"));

        assert_eq!(
            decode_orbit_note_url("orbit-note://open?target=Roadmap%23M11"),
            Some(("Roadmap".to_string(), Some("M11".to_string())))
        );
        assert_eq!(
            decode_orbit_note_url("orbit-note://open?target=Minha%20Nota%23Se%C3%A7%C3%A3o"),
            Some(("Minha Nota".to_string(), Some("Seção".to_string())))
        );
    }

    #[test]
    fn creates_project_daily_and_custom_notes_safely() {
        let vault = TempDir::new("create");

        let (proj_path, created1) = ensure_project_note(&vault.path, "Orbit: App/2").unwrap();
        assert!(created1);
        assert!(proj_path.is_file());
        assert_eq!(
            proj_path.file_name().and_then(|n| n.to_str()),
            Some("Orbit- App-2.md")
        );
        let (proj_path_2, created2) = ensure_project_note(&vault.path, "Orbit: App/2").unwrap();
        assert!(!created2);
        assert_eq!(proj_path, proj_path_2);

        let date = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        let (daily_path, d_created1) = ensure_daily_note(&vault.path, date).unwrap();
        assert!(d_created1);
        assert!(daily_path.ends_with(Path::new("Daily").join("2026-12-10.md")));
        let (_, d_created2) = ensure_daily_note(&vault.path, date).unwrap();
        assert!(!d_created2);

        let custom = create_note_in_vault(&vault.path, "Ideias/Nova Feature").unwrap();
        assert!(custom.is_file());
        assert!(create_note_in_vault(&vault.path, "../fora").is_err());
        assert!(create_note_in_vault(&vault.path, "   ").is_err());
    }

    #[test]
    fn handles_utf8_emoji_and_accented_note_names_without_panicking() {
        assert_eq!(strip_md_extension("ideia 🚀"), "ideia 🚀");
        assert_eq!(strip_md_extension("🚀"), "🚀");
        assert_eq!(strip_md_extension("ideia 🚀.md"), "ideia 🚀");
        assert_eq!(strip_md_extension("ÁÉ"), "ÁÉ");
        assert_eq!(strip_md_extension("Atenção"), "Atenção");
        assert_eq!(strip_md_extension("Resumo ÁÉ.MD"), "Resumo ÁÉ");
        assert_eq!(strip_md_extension(""), "");
        assert_eq!(strip_md_extension(".md"), "");

        let vault = TempDir::new("utf8");
        let rocket = vault.write("ideia 🚀.md", "# Ideia 🚀\n\nConteúdo com emoji.");
        let accents = vault.write("ÁÉ.md", "# ÁÉ\n\nVeja [[ideia 🚀]] e [[ÁÉ]].");
        let source = vault.write(
            "Resumo.md",
            "Links: [[ideia 🚀|Lançamento]] e [[áé#Seção]].",
        );

        let index = VaultIndex::scan(std::slice::from_ref(&vault.path));

        assert_eq!(
            index.resolve_wikilink("ideia 🚀").map(|n| &n.path),
            Some(&rocket)
        );
        assert_eq!(
            index.resolve_wikilink("ÁÉ").map(|n| &n.path),
            Some(&accents)
        );
        assert_eq!(
            index.resolve_wikilink("áé").map(|n| &n.path),
            Some(&accents)
        );

        let backlinks = index.backlinks_for(&rocket);
        assert_eq!(backlinks.len(), 2);
        assert!(backlinks.iter().any(|b| b.source_path == source));
        assert!(backlinks.iter().any(|b| b.source_path == accents));
    }
}
