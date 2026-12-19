//! Conflitos de merge dentro de um arquivo: le os marcadores `<<<<<<<`, `|||||||`, `=======`
//! e `>>>>>>>` e monta o arquivo resolvido a partir da escolha feita para cada conflito.

use std::path::Path;

use crate::git::{run_checked, GitError};

/// Trecho do arquivo: texto comum ou um conflito.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    Text(Vec<String>),
    Conflict(Conflict),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// Linhas do lado atual (HEAD, "minha versao").
    pub ours: Vec<String>,
    /// Linhas do ancestral comum, quando o git escreve no estilo diff3.
    pub base: Option<Vec<String>>,
    /// Rotulo depois de `|||||||`.
    pub base_label: String,
    /// Linhas do lado que entra ("versao deles").
    pub theirs: Vec<String>,
    /// Rotulo depois de `<<<<<<<` (ex.: `HEAD`).
    pub ours_label: String,
    /// Rotulo depois de `>>>>>>>` (ex.: `main`).
    pub theirs_label: String,
}

/// O que fica no lugar de um conflito.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Ours,
    Theirs,
    /// A minha versao e depois a deles.
    OursThenTheirs,
    /// A versao deles e depois a minha.
    TheirsThenOurs,
}

impl Conflict {
    pub fn lines_for(&self, choice: Choice) -> Vec<String> {
        match choice {
            Choice::Ours => self.ours.clone(),
            Choice::Theirs => self.theirs.clone(),
            Choice::OursThenTheirs => self.ours.iter().chain(&self.theirs).cloned().collect(),
            Choice::TheirsThenOurs => self.theirs.iter().chain(&self.ours).cloned().collect(),
        }
    }
}

/// Arquivo com conflitos, dividido em trechos.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConflictFile {
    pub segments: Vec<Segment>,
    /// O arquivo termina com quebra de linha.
    pub trailing_newline: bool,
    /// Usa `\r\n`.
    pub crlf: bool,
}

impl ConflictFile {
    pub fn conflicts(&self) -> impl Iterator<Item = &Conflict> {
        self.segments.iter().filter_map(|s| match s {
            Segment::Conflict(c) => Some(c),
            Segment::Text(_) => None,
        })
    }

    pub fn conflict_count(&self) -> usize {
        self.conflicts().count()
    }

    /// Monta o arquivo com uma escolha por conflito, na ordem. Conflitos sem escolha
    /// (`None`) voltam com os marcadores.
    pub fn resolve(&self, choices: &[Option<Choice>]) -> String {
        let picks: Vec<Option<Vec<String>>> = self
            .conflicts()
            .enumerate()
            .map(|(i, c)| choices.get(i).copied().flatten().map(|ch| c.lines_for(ch)))
            .collect();
        self.resolve_lines(&picks)
    }

    /// Como [`ConflictFile::resolve`], mas cada conflito recebe as linhas prontas (uma
    /// escolha ou um texto digitado). `None` volta com os marcadores.
    pub fn resolve_lines(&self, picks: &[Option<Vec<String>>]) -> String {
        let mut lines: Vec<String> = Vec::new();
        let mut index = 0usize;
        for seg in &self.segments {
            match seg {
                Segment::Text(t) => lines.extend(t.iter().cloned()),
                Segment::Conflict(c) => {
                    match picks.get(index).and_then(Option::as_ref) {
                        Some(picked) => lines.extend(picked.iter().cloned()),
                        None => {
                            lines.push(format!("<<<<<<< {}", c.ours_label).trim_end().to_string());
                            lines.extend(c.ours.iter().cloned());
                            if let Some(base) = &c.base {
                                lines.push(
                                    format!("||||||| {}", c.base_label).trim_end().to_string(),
                                );
                                lines.extend(base.iter().cloned());
                            }
                            lines.push("=======".to_string());
                            lines.extend(c.theirs.iter().cloned());
                            lines
                                .push(format!(">>>>>>> {}", c.theirs_label).trim_end().to_string());
                        }
                    }
                    index += 1;
                }
            }
        }
        let sep = if self.crlf { "\r\n" } else { "\n" };
        let mut out = lines.join(sep);
        if self.trailing_newline && !out.is_empty() {
            out.push_str(sep);
        }
        out
    }
}

fn marker<'a>(line: &'a str, mark: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(mark)?;
    if rest.is_empty() {
        Some("")
    } else {
        rest.strip_prefix(' ').map(str::trim_end)
    }
}

/// Le os marcadores de conflito de um arquivo. Um bloco sem fim vira texto comum, para
/// nunca perder linhas.
pub fn parse_conflicts(text: &str) -> ConflictFile {
    let crlf = text.contains("\r\n");
    let trailing_newline = text.ends_with('\n');
    let body = text.strip_suffix('\n').unwrap_or(text);
    let body = body.strip_suffix('\r').unwrap_or(body);
    let lines: Vec<&str> = if body.is_empty() && !trailing_newline {
        Vec::new()
    } else {
        body.split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l))
            .collect()
    };

    #[derive(PartialEq)]
    enum State {
        Text,
        Ours,
        Base,
        Theirs,
    }

    let mut segments = Vec::new();
    let mut text_buf: Vec<String> = Vec::new();
    let mut state = State::Text;
    let mut current = Conflict {
        ours: Vec::new(),
        base: None,
        base_label: String::new(),
        theirs: Vec::new(),
        ours_label: String::new(),
        theirs_label: String::new(),
    };
    let mut raw_block: Vec<String> = Vec::new();

    for line in lines {
        match state {
            State::Text => {
                if let Some(label) = marker(line, "<<<<<<<") {
                    if !text_buf.is_empty() {
                        segments.push(Segment::Text(std::mem::take(&mut text_buf)));
                    }
                    current = Conflict {
                        ours: Vec::new(),
                        base: None,
                        base_label: String::new(),
                        theirs: Vec::new(),
                        ours_label: label.to_string(),
                        theirs_label: String::new(),
                    };
                    raw_block = vec![line.to_string()];
                    state = State::Ours;
                } else {
                    text_buf.push(line.to_string());
                }
            }
            State::Ours | State::Base | State::Theirs => {
                raw_block.push(line.to_string());
                if let Some(label) = marker(line, "|||||||").filter(|_| state != State::Theirs) {
                    current.base = Some(Vec::new());
                    current.base_label = label.to_string();
                    state = State::Base;
                } else if state != State::Theirs && line == "=======" {
                    state = State::Theirs;
                } else if state == State::Theirs && marker(line, ">>>>>>>").is_some() {
                    current.theirs_label = marker(line, ">>>>>>>").unwrap_or("").to_string();
                    segments.push(Segment::Conflict(std::mem::replace(
                        &mut current,
                        Conflict {
                            ours: Vec::new(),
                            base: None,
                            base_label: String::new(),
                            theirs: Vec::new(),
                            ours_label: String::new(),
                            theirs_label: String::new(),
                        },
                    )));
                    raw_block.clear();
                    state = State::Text;
                } else {
                    match state {
                        State::Ours => current.ours.push(line.to_string()),
                        State::Base => {
                            if let Some(base) = current.base.as_mut() {
                                base.push(line.to_string());
                            }
                        }
                        State::Theirs => current.theirs.push(line.to_string()),
                        State::Text => {}
                    }
                }
            }
        }
    }
    if state != State::Text {
        // Bloco sem `>>>>>>>`: devolve as linhas como texto.
        text_buf.extend(raw_block);
    }
    if !text_buf.is_empty() {
        segments.push(Segment::Text(text_buf));
    }
    ConflictFile {
        segments,
        trailing_newline,
        crlf,
    }
}

/// Le o arquivo em conflito do disco.
pub fn read_conflict_file(root: &Path, path: &str) -> Result<ConflictFile, GitError> {
    let full = root.join(path);
    let bytes = std::fs::read(&full).map_err(|e| GitError::Failed(e.to_string()))?;
    let text = String::from_utf8(bytes)
        .map_err(|_| GitError::Failed(crate::i18n::tr("Arquivo binário").into()))?;
    Ok(parse_conflicts(&text))
}

/// Grava o arquivo resolvido e o marca como resolvido (`git add`).
pub fn save_resolution(root: &Path, path: &str, content: &str) -> Result<(), GitError> {
    let full = root.join(path);
    std::fs::write(&full, content).map_err(|e| GitError::Failed(e.to_string()))?;
    run_checked(root, &["add", "--", path]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "inicio\n<<<<<<< HEAD\nminha\n=======\ndeles\nmais deles\n>>>>>>> main\nmeio\n<<<<<<< HEAD\na\n||||||| base\nb\n=======\nc\n>>>>>>> main\nfim\n";

    #[test]
    fn parses_blocks_labels_and_base() {
        let f = parse_conflicts(FILE);
        assert_eq!(f.conflict_count(), 2);
        let c: Vec<&Conflict> = f.conflicts().collect();
        assert_eq!(c[0].ours, vec!["minha"]);
        assert_eq!(c[0].theirs, vec!["deles", "mais deles"]);
        assert_eq!(c[0].ours_label, "HEAD");
        assert_eq!(c[0].theirs_label, "main");
        assert_eq!(c[1].base.as_deref(), Some(&["b".to_string()][..]));
        assert!(f.trailing_newline);
    }

    #[test]
    fn resolves_with_each_choice() {
        let f = parse_conflicts(FILE);
        let out = f.resolve(&[Some(Choice::Ours), Some(Choice::Theirs)]);
        assert_eq!(out, "inicio\nminha\nmeio\nc\nfim\n");
        let out = f.resolve(&[Some(Choice::OursThenTheirs), Some(Choice::TheirsThenOurs)]);
        assert_eq!(out, "inicio\nminha\ndeles\nmais deles\nmeio\nc\na\nfim\n");
    }

    #[test]
    fn typed_lines_replace_a_conflict() {
        let f = parse_conflicts(FILE);
        let picks = vec![
            Some(vec!["escrita".to_string(), "a mão".to_string()]),
            Some(vec![]),
        ];
        assert_eq!(
            f.resolve_lines(&picks),
            "inicio\nescrita\na mão\nmeio\nfim\n"
        );
        // Um conflito sem escolha continua com os marcadores.
        let out = f.resolve_lines(&[None, Some(vec!["c".to_string()])]);
        assert!(out.starts_with("inicio\n<<<<<<< HEAD\n"));
        assert!(out.ends_with("meio\nc\nfim\n"));
    }

    #[test]
    fn unresolved_blocks_keep_their_markers() {
        let f = parse_conflicts(FILE);
        assert_eq!(f.resolve(&[None, None]), FILE);
    }

    #[test]
    fn keeps_crlf_and_missing_final_newline() {
        let text = "a\r\n<<<<<<< HEAD\r\nx\r\n=======\r\ny\r\n>>>>>>> outra\r\nz";
        let f = parse_conflicts(text);
        assert!(f.crlf);
        assert!(!f.trailing_newline);
        assert_eq!(f.resolve(&[Some(Choice::Theirs)]), "a\r\ny\r\nz");
        assert_eq!(f.resolve(&[None]), text);
    }

    #[test]
    fn unterminated_block_stays_as_text() {
        let text = "a\n<<<<<<< HEAD\nx\n=======\ny\n";
        let f = parse_conflicts(text);
        assert_eq!(f.conflict_count(), 0);
        assert_eq!(f.resolve(&[]), text);
    }

    #[test]
    fn markers_need_the_exact_shape() {
        // `<<<<<<<<` (8) ou texto colado nao sao marcadores.
        let text = "<<<<<<<< x\n<<<<<<<x\n";
        assert_eq!(parse_conflicts(text).conflict_count(), 0);
    }
}
