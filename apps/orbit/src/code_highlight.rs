//! Destaque de sintaxe do Orbit: as cores de palavras-chave, funcoes, variaveis, tipos,
//! strings e numeros no editor e na area de Git.
//!
//! O destaque padrao do iced so conhece as linguagens basicas do `syntect` (TypeScript, TSX,
//! TOML e outras ficavam sem cor) e os temas dele pintam poucas categorias (nomes de funcao e
//! variaveis ficavam com a cor do texto). Aqui usamos as linguagens do `two-face` e um tema
//! proprio, no estilo dos editores mais usados, com strings, numeros e comentarios vindos das
//! cores do tema do Orbit.

use std::collections::HashMap;
use std::ops::Range;
use std::str::FromStr;
use std::sync::{LazyLock, Mutex};

use iced::advanced::text::highlighter::{self, Format};
use iced::{Color, Font};
use syntect::highlighting::{
    self as hl, FontStyle, ScopeSelectors, StyleModifier, ThemeItem, ThemeSettings,
};
use syntect::parsing::{self, ScopeStack, ScopeStackOp, SyntaxReference, SyntaxSet};

use crate::theme::ThemeTokens;

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_no_newlines);

/// Temas ja montados, um por combinacao de cores (sao poucos: um por tema do Orbit em uso).
static THEMES: LazyLock<Mutex<HashMap<Palette, &'static hl::Theme>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

const LINES_PER_SNAPSHOT: usize = 50;

/// Cores do destaque. Strings, numeros e comentarios vem do tema do Orbit; o resto segue o
/// tom (claro ou escuro).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Palette {
    pub light: bool,
    string: [u8; 3],
    number: [u8; 3],
    comment: [u8; 3],
}

fn rgb8(c: Color) -> [u8; 3] {
    let [r, g, b, _] = c.into_rgba8();
    [r, g, b]
}

impl Palette {
    pub fn from_tokens(tokens: &ThemeTokens) -> Self {
        Self {
            light: tokens.is_light,
            string: rgb8(tokens.syntax_string),
            number: rgb8(tokens.syntax_number),
            comment: rgb8(tokens.text_muted),
        }
    }

    /// Paleta fixa para os testes.
    #[cfg(test)]
    pub fn sample(light: bool) -> Self {
        Self {
            light,
            string: [1, 2, 3],
            number: [4, 5, 6],
            comment: [7, 8, 9],
        }
    }
}

/// Configuracao do destaque: a linguagem (extensao ou nome) e as cores.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub token: String,
    pub palette: Palette,
}

impl Settings {
    pub fn new(token: &str, tokens: &ThemeTokens) -> Self {
        Self {
            token: token.to_string(),
            palette: Palette::from_tokens(tokens),
        }
    }
}

/// Uma cor de destaque (`None` deixa a cor normal do texto).
#[derive(Debug, Clone, Copy)]
pub struct Highlight(Option<Color>);

impl Highlight {
    pub fn color(&self) -> Option<Color> {
        self.0
    }

    /// Para o `text_editor`: so a cor; a fonte fica a do editor.
    pub fn editor_format(&self, _theme: &iced::Theme) -> Format<Font> {
        Format {
            color: self.0,
            font: None,
        }
    }
}

/// Se o Orbit sabe colorir essa linguagem.
pub fn knows(token: &str) -> bool {
    find_syntax(token).is_some()
}

fn find_syntax(token: &str) -> Option<&'static SyntaxReference> {
    let set: &'static SyntaxSet = &SYNTAXES;
    if token.is_empty() || token == "txt" {
        return None;
    }
    set.find_syntax_by_token(token)
        .or_else(|| set.find_syntax_by_extension(token))
        .or_else(|| match token {
            "h" => set.find_syntax_by_token("c"),
            "sh" | "zsh" => set.find_syntax_by_token("bash"),
            _ => None,
        })
}

fn syntax_for(token: &str) -> &'static SyntaxReference {
    let set: &'static SyntaxSet = &SYNTAXES;
    find_syntax(token).unwrap_or_else(|| set.find_syntax_plain_text())
}

fn color(hex: u32) -> hl::Color {
    hl::Color {
        r: (hex >> 16) as u8,
        g: (hex >> 8) as u8,
        b: hex as u8,
        a: 0xFF,
    }
}

fn from_rgb([r, g, b]: [u8; 3]) -> hl::Color {
    hl::Color { r, g, b, a: 0xFF }
}

/// Cores por categoria, no estilo do VS Code (Dark+ e Light+), que a maioria reconhece.
struct Colors {
    keyword: hl::Color,
    control: hl::Color,
    function: hl::Color,
    variable: hl::Color,
    constant: hl::Color,
    kind: hl::Color,
    tag: hl::Color,
    attribute: hl::Color,
    operator: hl::Color,
    escape: hl::Color,
    regex: hl::Color,
    heading: hl::Color,
}

fn colors(light: bool) -> Colors {
    if light {
        Colors {
            keyword: color(0x0000FF),
            control: color(0xAF00DB),
            function: color(0x795E26),
            variable: color(0x001080),
            constant: color(0x0070C1),
            kind: color(0x267F99),
            tag: color(0x800000),
            attribute: color(0xE50000),
            operator: color(0x3B3B3B),
            escape: color(0xEE0000),
            regex: color(0x811F3F),
            heading: color(0x0451A5),
        }
    } else {
        Colors {
            keyword: color(0x569CD6),
            control: color(0xC586C0),
            function: color(0xDCDCAA),
            variable: color(0x9CDCFE),
            constant: color(0x4FC1FF),
            kind: color(0x4EC9B0),
            tag: color(0x569CD6),
            attribute: color(0x9CDCFE),
            operator: color(0xD4D4D4),
            escape: color(0xD7BA7D),
            regex: color(0xD16969),
            heading: color(0x569CD6),
        }
    }
}

fn build_theme(p: Palette) -> hl::Theme {
    let c = colors(p.light);
    let string = from_rgb(p.string);
    let number = from_rgb(p.number);
    let comment = from_rgb(p.comment);
    let rules: Vec<(&str, hl::Color)> = vec![
        ("comment, punctuation.definition.comment", comment),
        ("string, punctuation.definition.string, meta.string", string),
        ("constant.character.escape, constant.other.placeholder", c.escape),
        ("string.regexp", c.regex),
        ("constant.numeric", number),
        (
            "constant.language, constant.other.boolean, constant.language.boolean",
            c.keyword,
        ),
        (
            "variable.other.constant, constant.other, support.constant, entity.name.constant, variable.other.enummember",
            c.constant,
        ),
        // Palavras de declaracao (`let`, `fn`, `class`, `import`...).
        (
            "keyword, storage.type, storage.modifier, keyword.declaration, keyword.other",
            c.keyword,
        ),
        // Fluxo (`if`, `return`, `await`...).
        (
            "keyword.control, keyword.control.flow, keyword.control.import, keyword.control.export, keyword.control.from, keyword.control.conditional, keyword.control.loop, keyword.control.return, keyword.operator.module",
            c.control,
        ),
        (
            "keyword.operator, punctuation.separator.key-value, punctuation.accessor",
            c.operator,
        ),
        // `new`, `typeof`, `in`, `as`... sao palavras, nao simbolos.
        (
            "keyword.operator.new, keyword.operator.word, keyword.operator.logical.python, keyword.operator.expression, keyword.operator.type",
            c.keyword,
        ),
        // Nomes de funcao, na definicao e na chamada.
        (
            "entity.name.function, support.function, variable.function, meta.function-call.identifier, meta.function-call variable.function, entity.name.method, support.function.builtin, meta.method-call entity.name.function",
            c.function,
        ),
        // Macros do Rust (`println!`) tambem sao chamadas.
        ("support.macro, entity.name.macro", c.function),
        // Variaveis, parametros e propriedades.
        (
            "variable, variable.other, variable.other.readwrite, variable.parameter, variable.other.object, variable.other.property, variable.other.member, support.variable.property, meta.object-literal.key, variable.other.field, entity.name.variable",
            c.variable,
        ),
        // `this`, `self`, `super`.
        ("variable.language", c.keyword),
        // Tipos, classes, interfaces, modulos.
        (
            "entity.name.type, entity.name.class, entity.name.struct, entity.name.enum, entity.name.interface, entity.name.trait, entity.name.namespace, entity.name.module, entity.other.inherited-class, support.class, support.type, storage.type.primitive, storage.type.numeric, meta.type, entity.name.type.class",
            c.kind,
        ),
        // Em JS e Python `function`, `def`, `class` vem como storage.type: sao palavras-chave.
        (
            "storage.type.function, storage.type.class, storage.type.js, storage.type.ts, storage.type.python, storage.type.function.python, storage.type.class.python, storage.type.interface, storage.type.type, storage.type.enum, storage.type.struct, storage.type.impl, storage.type.trait, storage.type.module, storage.type.fn, storage.type.var",
            c.keyword,
        ),
        // HTML, XML e JSX.
        ("entity.name.tag, punctuation.definition.tag", c.tag),
        ("entity.other.attribute-name", c.attribute),
        // Chaves de JSON, YAML e TOML.
        (
            "meta.mapping.key string, support.type.property-name, entity.name.tag.yaml, meta.tag.key, entity.name.key, variable.other.key, keyword.other.definition.ini",
            c.variable,
        ),
        // CSS.
        (
            "support.type.property-name.css, meta.property-name.css",
            c.variable,
        ),
        (
            "entity.other.attribute-name.class.css, entity.other.attribute-name.id.css",
            c.function,
        ),
        // Markdown.
        ("markup.heading, entity.name.section", c.heading),
        ("markup.bold, markup.italic", c.keyword),
        ("markup.raw, markup.inline.raw", string),
        ("markup.underline.link, meta.link", c.constant),
        ("markup.inserted", number),
        ("markup.deleted", c.regex),
        // Atributos do Rust (`#[derive]`) e decoradores.
        ("meta.annotation, meta.decorator, entity.name.function.decorator", c.kind),
        ("invalid", c.regex),
    ];
    let scopes = rules
        .into_iter()
        .filter_map(|(sel, col)| {
            Some(ThemeItem {
                scope: ScopeSelectors::from_str(sel).ok()?,
                style: StyleModifier {
                    foreground: Some(col),
                    background: None,
                    font_style: Some(FontStyle::empty()),
                },
            })
        })
        .collect();
    hl::Theme {
        name: Some("Orbit".into()),
        author: None,
        settings: ThemeSettings::default(),
        scopes,
    }
}

fn theme_for(p: Palette) -> &'static hl::Theme {
    let mut map = THEMES.lock().unwrap_or_else(|e| e.into_inner());
    map.entry(p)
        .or_insert_with(|| Box::leak(Box::new(build_theme(p))))
}

/// Destaque linha a linha, com pontos de retomada a cada 50 linhas (como o do iced), para
/// o editor nao redestacar o arquivo inteiro a cada tecla.
pub struct Highlighter {
    syntax: &'static SyntaxReference,
    highlighter: hl::Highlighter<'static>,
    /// Cores para os nomes que a gramatica deixa sem escopo (so em linguagens de codigo).
    names: Option<NameColors>,
    caches: Vec<(parsing::ParseState, ScopeStack)>,
    current_line: usize,
}

impl std::fmt::Debug for Highlighter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Highlighter")
            .field("syntax", &self.syntax.name)
            .field("current_line", &self.current_line)
            .finish()
    }
}

impl highlighter::Highlighter for Highlighter {
    type Settings = Settings;
    type Highlight = Highlight;
    type Iterator<'a> = Box<dyn Iterator<Item = (Range<usize>, Highlight)> + 'a>;

    fn new(settings: &Settings) -> Self {
        let syntax = syntax_for(&settings.token);
        Self {
            syntax,
            highlighter: hl::Highlighter::new(theme_for(settings.palette)),
            names: NameColors::for_syntax(syntax, settings.palette),
            caches: vec![(parsing::ParseState::new(syntax), ScopeStack::new())],
            current_line: 0,
        }
    }

    fn update(&mut self, settings: &Settings) {
        self.syntax = syntax_for(&settings.token);
        self.highlighter = hl::Highlighter::new(theme_for(settings.palette));
        self.names = NameColors::for_syntax(self.syntax, settings.palette);
        self.caches = vec![(parsing::ParseState::new(self.syntax), ScopeStack::new())];
        self.current_line = 0;
    }

    fn change_line(&mut self, line: usize) {
        let snapshot = line / LINES_PER_SNAPSHOT;
        if snapshot <= self.caches.len() {
            self.caches.truncate(snapshot);
            self.current_line = snapshot * LINES_PER_SNAPSHOT;
        } else {
            self.caches.truncate(1);
            self.current_line = 0;
        }
        let (parser, stack) = self
            .caches
            .last()
            .cloned()
            .unwrap_or_else(|| (parsing::ParseState::new(self.syntax), ScopeStack::new()));
        self.caches.push((parser, stack));
    }

    fn highlight_line(&mut self, line: &str) -> Self::Iterator<'_> {
        if self.current_line / LINES_PER_SNAPSHOT >= self.caches.len() {
            let last = self
                .caches
                .last()
                .cloned()
                .unwrap_or_else(|| (parsing::ParseState::new(self.syntax), ScopeStack::new()));
            self.caches.push(last);
        }
        self.current_line += 1;
        let Some((parser, stack)) = self.caches.last_mut() else {
            return Box::new(std::iter::empty());
        };
        let set: &'static SyntaxSet = &SYNTAXES;
        let ops = parser.parse_line(line, set).unwrap_or_default();
        let highlighter = &self.highlighter;
        let spans = ScopeRanges {
            ops,
            line_length: line.len(),
            index: 0,
            last: 0,
        }
        .filter_map(move |(range, op)| {
            let _ = stack.apply(&op);
            if range.is_empty() {
                return None;
            }
            let style = highlighter.style_mod_for_stack(&stack.scopes);
            let color = style.foreground.map(to_iced);
            Some((range, Highlight(color)))
        });
        match self.names {
            Some(names) => {
                let mut out = Vec::new();
                for (range, highlight) in spans {
                    if highlight.0.is_some() {
                        out.push((range, highlight));
                    } else {
                        names.split(line, range, &mut out);
                    }
                }
                Box::new(out.into_iter())
            }
            None => Box::new(spans),
        }
    }

    fn current_line(&self) -> usize {
        self.current_line
    }
}

fn to_iced(c: hl::Color) -> Color {
    Color::from_rgba8(c.r, c.g, c.b, f32::from(c.a) / 255.0)
}

/// Cores para os nomes que a gramatica deixa sem escopo. Varias gramaticas (Rust, Python,
/// Go...) nao marcam variaveis locais, chamadas de funcao e tipos; sem isso eles ficariam
/// com a cor do texto. Pelo formato do nome e pelo que vem depois dele:
/// `nome(` e `nome!(` sao chamadas, `Nome` e `nome::` sao tipos ou modulos, `NOME` e
/// constante e o resto e variavel.
#[derive(Debug, Clone, Copy)]
struct NameColors {
    function: Color,
    kind: Color,
    constant: Color,
    variable: Color,
}

/// Linguagens de codigo em que vale adivinhar pelo nome. Texto, Markdown, HTML e
/// configuracao ficam de fora: la uma palavra solta e texto, nao variavel.
const CODE_SYNTAXES: &[&str] = &[
    "Rust",
    "Python",
    "Go",
    "C",
    "C++",
    "C#",
    "Java",
    "Kotlin",
    "Swift",
    "Scala",
    "Dart",
    "JavaScript",
    "JavaScript (Babel)",
    "TypeScript",
    "TypeScriptReact",
    "Ruby",
    "PHP",
    "Lua",
    "Zig",
];

impl NameColors {
    fn for_syntax(syntax: &SyntaxReference, palette: Palette) -> Option<Self> {
        if !CODE_SYNTAXES.contains(&syntax.name.as_str()) {
            return None;
        }
        let c = colors(palette.light);
        Some(Self {
            function: to_iced(c.function),
            kind: to_iced(c.kind),
            constant: to_iced(c.constant),
            variable: to_iced(c.variable),
        })
    }

    /// Cor de um nome que comeca em `start` e termina em `end` na linha.
    fn color(&self, line: &str, start: usize, end: usize) -> Color {
        let name = &line[start..end];
        let rest = line[end..].trim_start();
        let after_bang = rest.strip_prefix('!').map(str::trim_start);
        if rest.starts_with('(') || after_bang.is_some_and(|r| r.starts_with(['(', '[', '{'])) {
            return self.function;
        }
        let first = name.chars().next().unwrap_or('a');
        let has_lower = name.chars().any(|ch| ch.is_ascii_lowercase());
        if first.is_ascii_uppercase() && !has_lower && name.len() > 1 {
            return self.constant;
        }
        if first.is_ascii_uppercase() || rest.starts_with("::") {
            return self.kind;
        }
        self.variable
    }

    /// Divide um trecho sem cor em nomes coloridos e o resto sem cor.
    fn split(&self, line: &str, range: Range<usize>, out: &mut Vec<(Range<usize>, Highlight)>) {
        let text = &line[range.clone()];
        let mut plain_from = range.start;
        let mut chars = text.char_indices().peekable();
        while let Some((i, ch)) = chars.next() {
            if !(ch.is_alphabetic() || ch == '_') {
                continue;
            }
            // Um nome logo depois de letra ou digito e continuacao de outra coisa (`0x1f`).
            let start = range.start + i;
            let prev = line[..start].chars().next_back();
            let mut end = start + ch.len_utf8();
            while let Some(&(j, c)) = chars.peek() {
                if c.is_alphanumeric() || c == '_' {
                    end = range.start + j + c.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            if prev.is_some_and(|p| p.is_alphanumeric() || p == '_' || p == '$') {
                continue;
            }
            if start > plain_from {
                out.push((plain_from..start, Highlight(None)));
            }
            out.push((start..end, Highlight(Some(self.color(line, start, end)))));
            plain_from = end;
        }
        if range.end > plain_from {
            out.push((plain_from..range.end, Highlight(None)));
        }
    }
}

/// Trechos da linha entre uma mudanca de escopo e a seguinte.
struct ScopeRanges {
    ops: Vec<(usize, ScopeStackOp)>,
    line_length: usize,
    index: usize,
    last: usize,
}

impl Iterator for ScopeRanges {
    type Item = (Range<usize>, ScopeStackOp);

    fn next(&mut self) -> Option<Self::Item> {
        if self.index > self.ops.len() {
            return None;
        }
        let next = if self.index == self.ops.len() {
            self.line_length
        } else {
            self.ops[self.index].0
        };
        let range = self.last..next;
        self.last = next;
        let op = if self.index == 0 {
            ScopeStackOp::Noop
        } else {
            self.ops[self.index - 1].1.clone()
        };
        self.index += 1;
        Some((range, op))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::advanced::text::highlighter::Highlighter as _;

    fn palette(light: bool) -> Palette {
        Palette::sample(light)
    }

    /// Cor de cada palavra da linha (pelo primeiro byte dela).
    fn color_of(token: &str, light: bool, lines: &[&str], word: &str) -> Option<Color> {
        let mut h = Highlighter::new(&Settings {
            token: token.into(),
            palette: palette(light),
        });
        for line in lines {
            let spans: Vec<_> = h.highlight_line(line).collect();
            if let Some(at) = line.find(word) {
                return spans
                    .iter()
                    .find(|(r, _)| r.contains(&at))
                    .and_then(|(_, hl)| hl.color());
            }
        }
        None
    }

    fn hex(c: Option<Color>) -> String {
        c.map(|c| {
            let [r, g, b, _] = c.into_rgba8();
            format!("{r:02X}{g:02X}{b:02X}")
        })
        .unwrap_or_else(|| "-".into())
    }

    #[test]
    fn functions_variables_and_types_get_their_own_colors() {
        let js = [
            "export function total(itens) {",
            "  const soma = itens.reduce((s, i) => s + i.preco, 0);",
            "  console.log('ok');",
            "}",
        ];
        assert_eq!(hex(color_of("js", true, &js, "total")), "795E26");
        assert_eq!(hex(color_of("js", true, &js, "soma")), "001080");
        assert_eq!(hex(color_of("js", true, &js, "reduce")), "795E26");
        assert_eq!(hex(color_of("js", true, &js, "'ok'")), "010203");
        assert_eq!(hex(color_of("js", true, &js, "0)")), "040506");

        let rs = [
            "struct Conta { saldo: u32 }",
            "fn somar(a: u32) -> String {",
            "    let total = a + 1;",
            "    total.to_string()",
            "}",
        ];
        assert_eq!(hex(color_of("rs", true, &rs, "somar")), "795E26");
        assert_eq!(hex(color_of("rs", true, &rs, "Conta")), "267F99");
        assert_eq!(hex(color_of("rs", true, &rs, "u32")), "0000FF");
        assert_eq!(hex(color_of("rs", true, &rs, "to_string")), "795E26");
        // Nomes que a gramatica do Rust deixa sem escopo.
        assert_eq!(hex(color_of("rs", true, &rs, "total")), "001080");
        let rs2 = [
            "use std::collections::HashMap;",
            "log::info!(\"x\"); let v = Foo::new(LIMITE);",
        ];
        assert_eq!(hex(color_of("rs", true, &rs2, "std")), "267F99");
        assert_eq!(hex(color_of("rs", true, &rs2, "HashMap")), "267F99");
        assert_eq!(hex(color_of("rs", true, &rs2, "info")), "795E26");
        assert_eq!(hex(color_of("rs", true, &rs2, "new")), "795E26");
        assert_eq!(hex(color_of("rs", true, &rs2, "LIMITE")), "0070C1");
        // Texto comum nao vira variavel.
        assert_eq!(
            hex(color_of("md", true, &["Um texto qualquer"], "texto")),
            "-"
        );
        assert_eq!(hex(color_of("rs", true, &rs, "fn")), "0000FF");
    }

    #[test]
    fn typescript_and_toml_are_colored_too() {
        for token in [
            "ts",
            "tsx",
            "jsx",
            "toml",
            "ps1",
            "scss",
            "ini",
            "Dockerfile",
        ] {
            assert!(knows(token), "{token}");
        }
        assert!(!knows("txt"));
        let ts = ["function soma(a: number): number {", "  return a + 1;", "}"];
        assert_eq!(hex(color_of("ts", false, &ts, "soma")), "DCDCAA");
        assert_eq!(hex(color_of("ts", false, &ts, "number")), "4EC9B0");
    }

    #[test]
    fn one_theme_per_palette() {
        let a = theme_for(palette(true));
        let b = theme_for(palette(true));
        assert!(std::ptr::eq(a, b));
        assert!(!std::ptr::eq(a, theme_for(palette(false))));
    }
}
