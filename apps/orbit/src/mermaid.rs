//! Diagramas `mermaid` da prévia de Markdown. Cada bloco ```` ```mermaid ```` vira SVG pelo
//! merman, que roda em Rust puro e sem rede. A conta roda numa thread de fundo; a interface só
//! recebe o SVG pronto.

use std::panic::{catch_unwind, AssertUnwindSafe};

use std::sync::{Arc, OnceLock};

use iced::futures::channel::mpsc;
use iced::widget::image;
use merman::theme::Color;
use merman::{MermaidConfig, RenderError, Renderer};
use resvg::{tiny_skia, usvg};
use serde_json::{json, Value};

use crate::file_preview::parse_svg;
use crate::i18n::{tr, trf};
use crate::note_cells::{is_closing_fence, opening_fence};

/// Escala mínima para encolher o diagrama até a coluna; abaixo dela ele ganha rolagem.
const MIN_FIT_SCALE: f32 = 0.5;
const FONT: &str = "Arial, sans-serif";
/// Largura da coluna da prévia de Markdown: 860 px menos o padding de 32 px dos dois lados.
pub const COLUMN_WIDTH: f32 = 796.0;
/// Margem do cartão claro que mostra o diagrama claro numa prévia escura.
pub const CARD_PADDING: f32 = 8.0;
/// Escala da imagem rasterizada sobre o tamanho lógico. O app não conhece o fator de escala da
/// janela, então usa 2 (texto nítido em telas de 1x e 2x).
pub const PICTURE_SCALE: f32 = 2.0;
/// Limites do raster em pixels físicos: lado maior e área total (memória é o que pesa).
const MAX_PHYSICAL_SIDE: f32 = 32768.0;
const MAX_PHYSICAL_AREA: f32 = 24_000_000.0;
/// Lado maior do diagrama em pixels lógicos (tamanho natural, sem encolher até aqui).
const MAX_LOGICAL_SIDE: f32 = 16384.0;
/// Lado máximo de cada pedaço do raster. Acima de 2048 o iced quebra a imagem em fragmentos
/// do atlas (vendor/iced_wgpu/src/image/atlas.rs:220); pedaços de 2048 evitam esse caminho.
const TILE_PHYSICAL: u32 = 2048;
/// Código de erro do merman para um tipo de diagrama que ele não reconhece ou não desenha.
const UNSUPPORTED_CODE: &str = "merman.parse.unsupported_diagram";
/// Trecho da mensagem do merman quando o desenho pede a feature `parity-svg`, que o Orbit não
/// liga: a ele cai no estilo próprio do diagrama (tema, `%%{init}`) e não em `native-compact`.
const PARITY_MARKER: &str = "`parity-svg`";

/// Um pedaço da nota: texto Markdown, ou um bloco `mermaid` com seu código e o texto original.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawPart {
    Markdown(String),
    Diagram { code: String, raw: String },
}

/// Diagrama pronto para desenhar, como SVG. `dark` é `None` quando só o tema claro desenhou
/// (por exemplo com um `%%{init}` do autor): a prévia escura mostra o claro num cartão claro.
#[derive(Debug, Clone)]
pub struct Diagram {
    pub light: String,
    pub dark: Option<String>,
    /// Tamanho natural em px (largura, altura).
    pub size: (f32, f32),
    /// `title:` do front matter, quando o desenho saiu do código sem front matter (ver `simplify`).
    pub title: Option<String>,
}

/// Separa a nota nos blocos `mermaid` fechados e não vazios. Sem diagrama, volta o texto
/// inteiro como uma parte só.
pub fn split_diagrams(source: &str) -> Vec<RawPart> {
    let mut out = Vec::new();
    let mut markdown_buf = String::new();
    let mut lines = source.split_inclusive('\n');

    while let Some(line) = lines.next() {
        let Some((fence, info)) = opening_fence(line) else {
            markdown_buf.push_str(line);
            continue;
        };
        // Junta o bloco até a cerca de fechamento (ou o fim da nota).
        let mut body = String::new();
        let mut closed = false;
        let mut raw = line.to_string();
        for inner in lines.by_ref() {
            raw.push_str(inner);
            if is_closing_fence(inner, &fence) {
                closed = true;
                break;
            }
            body.push_str(inner);
        }
        let lang = info
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let code = body.replace("\r\n", "\n").trim().to_string();
        if closed && lang == "mermaid" && !code.is_empty() {
            if !markdown_buf.is_empty() {
                out.push(RawPart::Markdown(std::mem::take(&mut markdown_buf)));
            }
            out.push(RawPart::Diagram { code, raw });
            continue;
        }
        markdown_buf.push_str(&raw);
    }
    if out.is_empty() {
        return vec![RawPart::Markdown(source.to_string())];
    }
    if !markdown_buf.is_empty() {
        out.push(RawPart::Markdown(markdown_buf));
    }
    out
}

/// Desenha o diagrama em SVG. Erro de sintaxe ou pânico do merman vira `Err`; um tema escuro
/// que não pode ser desenhado deixa só o claro.
pub fn render(code: &str) -> Result<Diagram, String> {
    let drawn = catch_unwind(AssertUnwindSafe(|| draw_both(code)))
        .map_err(|_| tr("Erro interno ao desenhar o diagrama.").to_string())?
        .map_err(|failure| failure.message())?;
    let size = parse_svg(&drawn.light)?;
    Ok(Diagram {
        light: drawn.light,
        dark: drawn.dark,
        size,
        title: drawn.title,
    })
}

/// Um diagrama a desenhar: sem `diagram` o SVG é feito agora (merman); com ele, só o raster
/// muda (troca de tema). `light` e `scale` dizem qual imagem é pedida.
#[derive(Debug, Clone)]
pub struct Request {
    pub code: String,
    pub diagram: Option<Diagram>,
    pub light: bool,
    pub scale: f32,
}

/// Resultado de um pedido: o SVG e a imagem prontos para desenhar.
#[derive(Debug, Clone)]
pub struct Done {
    pub code: String,
    pub light: bool,
    pub scale: f32,
    pub result: Result<(Diagram, Picture), String>,
}

/// Imagem já rasterizada, pronta para o widget `image`: tamanho lógico, se rola na horizontal,
/// se é o cartão claro do tema escuro, a variante desenhada e os pedaços (de até 2048 px).
#[derive(Debug, Clone)]
pub struct Picture {
    pub tiles: Vec<Tile>,
    pub size: (f32, f32),
    pub scrolls: bool,
    pub card: bool,
    pub light: bool,
}

/// Pedaço do raster: a alça e a posição e o tamanho lógicos dentro da imagem.
#[derive(Debug, Clone)]
pub struct Tile {
    pub handle: image::Handle,
    pub y: f32,
    pub size: (f32, f32),
}

/// Desenha os pedidos um depois do outro numa thread de fundo e entrega cada resultado
/// assim que fica pronto. Um pânico vira `Err` daquele pedido; se a thread não nasce, todos
/// os pedidos recebem `Err`.
pub fn start(requests: Vec<Request>) -> mpsc::UnboundedReceiver<Done> {
    let (tx, rx) = mpsc::unbounded();
    let fallback: Vec<(String, bool, f32)> = requests
        .iter()
        .map(|request| (request.code.clone(), request.light, request.scale))
        .collect();
    let sender = tx.clone();
    let spawned = std::thread::Builder::new()
        .name("orbit-mermaid".into())
        .spawn(move || {
            for request in &requests {
                let done = work(request);
                if sender.unbounded_send(done).is_err() {
                    break;
                }
            }
        });
    if spawned.is_err() {
        let message = tr("O desenho do diagrama foi interrompido.").to_string();
        for (code, light, scale) in fallback {
            let _ = tx.unbounded_send(Done {
                code,
                light,
                scale,
                result: Err(message.clone()),
            });
        }
    }
    rx
}

fn work(request: &Request) -> Done {
    let result = catch_unwind(AssertUnwindSafe(
        || -> Result<(Diagram, Picture), String> {
            let diagram = match &request.diagram {
                Some(diagram) => diagram.clone(),
                None => render(&request.code)?,
            };
            let picture = picture(&diagram, request.light, request.scale)?;
            Ok((diagram, picture))
        },
    ))
    .unwrap_or_else(|_| Err(tr("Erro interno ao desenhar o diagrama.").to_string()));
    Done {
        code: request.code.clone(),
        light: request.light,
        scale: request.scale,
        result,
    }
}

/// Imagem do diagrama na variante pedida. Sem versão escura, o tema escuro usa o claro dentro
/// de um cartão claro, numa coluna um pouco mais estreita.
pub fn picture(diagram: &Diagram, light: bool, scale: f32) -> Result<Picture, String> {
    let card = !light && diagram.dark.is_none();
    let svg = match (&diagram.dark, light) {
        (Some(dark), false) => dark,
        _ => &diagram.light,
    };
    let column = if card {
        COLUMN_WIDTH - 2.0 * CARD_PADDING
    } else {
        COLUMN_WIDTH
    };
    let (w, h, scrolls) = display_size(diagram.size, column);
    let plan = plan(scale, (w, h));
    let tiles = raster(svg, plan)?;
    Ok(Picture {
        tiles,
        size: plan.logical,
        scrolls,
        card,
        light,
    })
}

/// Plano do raster: tamanho lógico final, tamanho físico e o fator físico por lógico.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plan {
    pub logical: (f32, f32),
    pub physical: (u32, u32),
    pub factor: f32,
}

/// Escolhe o raster: o tamanho lógico natural e a escala `scale`, a não ser que os limites
/// peçam menos. Primeiro baixa a escala (até 1); só abaixo de 1 encolhe o tamanho lógico,
/// para a imagem nunca ser esticada acima dos próprios pixels.
pub fn plan(scale: f32, logical: (f32, f32)) -> Plan {
    let (lw, lh) = (logical.0.max(1.0), logical.1.max(1.0));
    let longest = lw.max(lh);
    let cap = (MAX_PHYSICAL_SIDE / longest).min((MAX_PHYSICAL_AREA / (lw * lh)).sqrt());
    let mut k = scale.max(1.0);
    let mut logical = (lw, lh);
    if k > cap {
        k = cap.max(1.0);
    }
    if cap < 1.0 {
        logical = (lw * cap, lh * cap);
        k = 1.0;
    }
    // Arredondar pode passar da área por um pixel: desce a escala (ou, a 1x, o lado lógico)
    // até caber.
    let (mut pw, mut ph) = physical_pair(logical, k);
    while (pw as f32) * (ph as f32) > MAX_PHYSICAL_AREA {
        if k > 1.0 {
            k = (k * 0.9999).max(1.0);
        } else {
            logical = (logical.0 * 0.9999, logical.1 * 0.9999);
        }
        (pw, ph) = physical_pair(logical, k);
    }
    Plan {
        logical,
        physical: (pw, ph),
        factor: pw as f32 / logical.0,
    }
}

fn physical_pair(logical: (f32, f32), k: f32) -> (u32, u32) {
    (
        (logical.0 * k).round().clamp(1.0, MAX_PHYSICAL_SIDE) as u32,
        (logical.1 * k).round().clamp(1.0, MAX_PHYSICAL_SIDE) as u32,
    )
}

/// Rasteriza o SVG em pedaços de até `TILE_PHYSICAL` px. Cada pedaço é desenhado direto no
/// seu pixmap (sem uma cópia da imagem inteira) e vira uma alça `image` feita uma vez.
fn raster(svg: &str, plan: Plan) -> Result<Vec<Tile>, String> {
    let options = usvg::Options {
        fontdb: fonts(),
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_str(svg, &options).map_err(|err| err.to_string())?;
    let natural = tree.size();
    let (pw, ph) = plan.physical;
    let sx = pw as f32 / natural.width();
    let sy = ph as f32 / natural.height();
    let mut tiles = Vec::new();
    let mut y0 = 0;
    while y0 < ph {
        let th = TILE_PHYSICAL.min(ph - y0);
        let mut x0 = 0;
        while x0 < pw {
            let tw = TILE_PHYSICAL.min(pw - x0);
            let mut pixmap = tiny_skia::Pixmap::new(tw, th)
                .ok_or_else(|| tr("Erro interno ao desenhar o diagrama.").to_string())?;
            let transform =
                tiny_skia::Transform::from_row(sx, 0.0, 0.0, sy, -(x0 as f32), -(y0 as f32));
            resvg::render(&tree, transform, &mut pixmap.as_mut());
            // O pixmap é pré-multiplicado; a imagem do iced espera RGBA sem pré-multiplicação.
            let pixels: Vec<u8> = pixmap
                .pixels()
                .iter()
                .flat_map(|pixel| {
                    let color = pixel.demultiply();
                    [color.red(), color.green(), color.blue(), color.alpha()]
                })
                .collect();
            tiles.push(Tile {
                handle: image::Handle::from_rgba(tw, th, pixels),
                y: y0 as f32 / plan.factor,
                size: (tw as f32 / plan.factor, th as f32 / plan.factor),
            });
            x0 += tw;
        }
        y0 += th;
    }
    Ok(tiles)
}

/// Fontes do sistema, lidas uma vez na thread de desenho. Sem Arial (Linux, por exemplo), o
/// `sans-serif` do fontdb continua apontando para Arial e o texto some; então escolhe outra
/// família instalada como sans-serif (`fallback_sans`). Sem nenhuma fonte, o texto não é
/// desenhado (sem pânico).
fn fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_system_fonts();
            let has_arial = db
                .faces()
                .any(|face| face.families.iter().any(|(name, _)| name == "Arial"));
            if !has_arial {
                let faces: Vec<FaceName> = db
                    .faces()
                    .flat_map(|face| {
                        face.families.iter().map(|(name, _)| FaceName {
                            family: name.clone(),
                            monospaced: face.monospaced,
                            normal: face.style == usvg::fontdb::Style::Normal,
                        })
                    })
                    .collect();
                if let Some(name) = fallback_sans(&faces) {
                    db.set_sans_serif_family(name);
                }
            }
            Arc::new(db)
        })
        .clone()
}

/// Uma família instalada, com o que `fallback_sans` precisa saber sobre ela.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FaceName {
    pub family: String,
    pub monospaced: bool,
    pub normal: bool,
}

/// Famílias sans-serif legíveis, na ordem de preferência (quando instaladas).
const READABLE_SANS: &[&str] = &[
    "Liberation Sans",
    "Arimo",
    "Helvetica",
    "Helvetica Neue",
    "DejaVu Sans",
    "Noto Sans",
    "Ubuntu",
    "Cantarell",
    "Open Sans",
    "Segoe UI",
];

/// Família para o sans-serif quando Arial não está instalada: a primeira preferida que existe;
/// senão a primeira família normal e não monoespaçada, sem nome de emoji, símbolo, ícone ou
/// fórmula; senão a primeira de todas. `None` só sem nenhuma família.
pub fn fallback_sans(faces: &[FaceName]) -> Option<String> {
    for preferred in READABLE_SANS {
        if faces.iter().any(|face| face.family == *preferred) {
            return Some((*preferred).to_string());
        }
    }
    const SPECIAL: &[&str] = &["Emoji", "Symbol", "Icon", "Math"];
    let readable = faces.iter().find(|face| {
        face.normal && !face.monospaced && !SPECIAL.iter().any(|word| face.family.contains(word))
    });
    readable
        .or_else(|| faces.first())
        .map(|face| face.family.clone())
}
/// Tamanho em que o diagrama é desenhado numa coluna de `column_width` px: o natural se cabe;
/// encolhido se a escala fica em 0,5 ou mais; natural com rolagem horizontal se não. Em todo
/// caso nenhum lado passa de 4096 px. Devolve (largura, altura, rola na horizontal).
pub fn display_size(size: (f32, f32), column_width: f32) -> (f32, f32, bool) {
    let (w, h) = size;
    if !(w > 0.0 && h > 0.0) {
        return (0.0, 0.0, false);
    }
    let shrink = column_width / w;
    let scale = if w <= column_width || shrink < MIN_FIT_SCALE {
        1.0
    } else {
        shrink
    };
    let scale = scale.min(MAX_LOGICAL_SIDE / w).min(MAX_LOGICAL_SIDE / h);
    let (w, h) = (w * scale, h * scale);
    (w, h, w > column_width + 0.5)
}

/// Por que um diagrama não foi desenhado.
#[derive(Debug)]
enum Failure {
    /// Tipo de diagrama que o merman não reconhece ou não desenha (`xychart-beta`...).
    Unsupported(String),
    /// Estilo do diagrama (tema, `%%{init}`) que pede a feature `parity-svg`.
    CustomStyle,
    Other(String),
}

impl Failure {
    fn message(&self) -> String {
        match self {
            Failure::Unsupported(kind) if kind.is_empty() => {
                tr("Este tipo de diagrama ainda não é suportado na prévia.").to_string()
            }
            Failure::Unsupported(kind) => trf(
                "O tipo de diagrama \"{kind}\" ainda não é suportado na prévia.",
                &[("kind", &kind)],
            ),
            Failure::CustomStyle => {
                tr("O estilo deste diagrama não é suportado na prévia.").to_string()
            }
            Failure::Other(text) => text.clone(),
        }
    }
}

/// Os SVGs do código nas duas cores, com o título do front matter quando foi preciso
/// simplificar o código.
struct Drawn {
    light: String,
    dark: Option<String>,
    title: Option<String>,
}

/// Desenha com os temas do Orbit. Se o claro ou o escuro pede `parity-svg` por causa do estilo
/// do próprio diagrama (front matter `config:`, `%%{init}%%`), refaz os dois a partir do código
/// simplificado; sem nada a tirar, o claro vale e o escuro vira `None`.
fn draw_both(code: &str) -> Result<Drawn, Failure> {
    let light = draw_light(code);
    let dark = draw_dark(code);
    let custom =
        matches!(light, Err(Failure::CustomStyle)) || matches!(dark, Err(Failure::CustomStyle));
    let (simplified, title) = simplify(code);
    if !custom || simplified == code {
        let (light, dark) = resolve(light, dark)?;
        return Ok(Drawn {
            light,
            dark,
            title: None,
        });
    }
    let light = draw_light(&simplified)?;
    Ok(Drawn {
        light,
        dark: draw_dark(&simplified).ok(),
        title,
    })
}

/// O claro vale ou falha; o escuro vira `None` quando não desenha.
fn resolve(
    light: Result<String, Failure>,
    dark: Result<String, Failure>,
) -> Result<(String, Option<String>), Failure> {
    let light = light?;
    Ok((light, dark.ok()))
}

/// Código sem o front matter e sem as diretivas `%%{init}%%`, `%%{initialize}%%` e `%%{wrap}%%`
/// (de uma linha ou de várias), para que o desenho use os temas do Orbit. Devolve também o
/// `title:` do front matter. Só o `---` do começo conta como front matter; sem o `---` de
/// fechamento nada muda.
pub fn simplify(source: &str) -> (String, Option<String>) {
    let lines: Vec<&str> = source.split_inclusive('\n').collect();
    let mut title = None;
    let mut start = 0;
    if lines.first().map(|line| line.trim()) == Some("---") {
        if let Some(close) = lines.iter().skip(1).position(|line| line.trim() == "---") {
            let close = close + 1;
            for line in &lines[1..close] {
                if let Some(value) = line.trim().strip_prefix("title:") {
                    let value = unquote(value.trim());
                    if !value.is_empty() {
                        title = Some(value);
                    }
                }
            }
            start = close + 1;
        }
    }
    let mut kept = String::new();
    let mut i = start;
    while i < lines.len() {
        if is_init_directive(lines[i].trim()) {
            if let Some(end) = lines[i..].iter().position(|line| line.contains("}%%")) {
                i += end + 1;
                continue;
            }
        }
        kept.push_str(lines[i]);
        i += 1;
    }
    if start == 0 && kept == source {
        return (source.to_string(), None);
    }
    (kept, title)
}

fn is_init_directive(trimmed: &str) -> bool {
    trimmed.strip_prefix("%%{").is_some_and(|rest| {
        rest.starts_with("init") || rest.starts_with("initialize") || rest.starts_with("wrap")
    })
}

fn unquote(value: &str) -> String {
    let quoted = value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')));
    if quoted {
        value[1..value.len() - 1].to_string()
    } else {
        value.to_string()
    }
}

fn draw_light(code: &str) -> Result<String, Failure> {
    draw(
        code,
        site_config("default", json!({ "fontFamily": FONT })),
        None,
    )
}

/// Tema escuro próprio do Orbit (`base`). Os tipos que o `base` não desenha em `native-compact`
/// (class, state, er, mindmap) usam o tema `default` com as mesmas cores, mais as variáveis
/// que esse tema usa para os nós e as cores de categoria.
fn draw_dark(code: &str) -> Result<String, Failure> {
    draw(code, site_config("base", dark_variables()), Some("#18181b")).or_else(|_| {
        draw(
            code,
            site_config("default", default_dark_variables()),
            Some("#18181b"),
        )
    })
}

/// Variáveis do tema `default` para o escuro: nós, textos de classe, setas e cores de categoria.
fn default_dark_variables() -> Value {
    const EXTRA: &[(&str, &str)] = &[
        ("mainBkg", "#27272a"),
        ("nodeBkg", "#27272a"),
        ("nodeBorder", "#71717a"),
        ("textColor", "#e4e4e7"),
        ("classText", "#e4e4e7"),
        ("lineColor", "#a1a1aa"),
        ("edgeLabelBackground", "#18181b"),
        ("actorBkg", "#27272a"),
        ("actorBorder", "#71717a"),
        ("actorTextColor", "#e4e4e7"),
        ("stateBkg", "#27272a"),
        ("stateLabelColor", "#e4e4e7"),
        ("labelBackgroundColor", "#27272a"),
        ("labelColor", "#e4e4e7"),
        ("compositeBackground", "#1f1f23"),
        ("compositeTitleBackground", "#27272a"),
        ("altBackground", "#27272a"),
        ("transitionColor", "#a1a1aa"),
        ("transitionLabelColor", "#e4e4e7"),
    ];
    let mut variables = dark_variables();
    if let Value::Object(map) = &mut variables {
        for (name, color) in EXTRA {
            map.insert((*name).to_string(), json!(color));
        }
    }
    variables
}

fn draw(code: &str, config: MermaidConfig, background: Option<&str>) -> Result<String, Failure> {
    let mut builder = Renderer::builder().with_site_config(config);
    if let Some(color) = background {
        let color = Color::parse(color).map_err(|err| Failure::Other(err.to_string()))?;
        builder = builder.with_background(color);
    }
    let renderer = builder
        .build()
        .map_err(|err| Failure::Other(err.to_string()))?;
    match renderer.render_svg(code) {
        Ok(output) => Ok(output.svg().to_string()),
        Err(err) => Err(classify(&err)),
    }
}

fn classify(err: &RenderError) -> Failure {
    if let RenderError::Parse(diagnostic) = err {
        let details = diagnostic.terminal_diagnostic_details();
        if details.code == UNSUPPORTED_CODE {
            return Failure::Unsupported(details.diagram_type.unwrap_or_default());
        }
    }
    let text = err.to_string();
    if text.contains(PARITY_MARKER) {
        Failure::CustomStyle
    } else {
        Failure::Other(text)
    }
}

fn site_config(theme: &str, variables: Value) -> MermaidConfig {
    MermaidConfig::from_value(json!({
        "theme": theme,
        "fontFamily": FONT,
        "themeVariables": variables,
    }))
}

const DARK_COLORS: &[(&str, &str)] = &[
    ("background", "#18181b"),
    ("fontFamily", FONT),
    ("primaryColor", "#27272a"),
    ("primaryTextColor", "#e4e4e7"),
    ("primaryBorderColor", "#71717a"),
    ("lineColor", "#a1a1aa"),
    ("edgeLabelBackground", "#18181b"),
    ("attributeBackgroundColorOdd", "#27272a"),
    ("attributeBackgroundColorEven", "#1f1f23"),
    ("rowOdd", "#27272a"),
    ("rowEven", "#1f1f23"),
    ("tertiaryColor", "#1f1f23"),
    ("tertiaryBorderColor", "#3f3f46"),
    ("tertiaryTextColor", "#e4e4e7"),
    ("clusterBkg", "#1f1f23"),
    ("clusterBorder", "#3f3f46"),
    ("titleColor", "#e4e4e7"),
    ("sectionBkgColor", "#1f1f23"),
    ("altSectionBkgColor", "#27272a"),
    ("sectionBkgColor2", "#27272a"),
    ("gridColor", "#3f3f46"),
    ("taskBkgColor", "#3b4a6b"),
    ("taskBorderColor", "#7c8fc4"),
    ("taskTextColor", "#f4f4f5"),
    ("taskTextDarkColor", "#f4f4f5"),
    ("taskTextOutsideColor", "#e4e4e7"),
    ("taskTextClickableColor", "#a5b4fc"),
    ("activeTaskBkgColor", "#4f63a0"),
    ("activeTaskBorderColor", "#a5b4fc"),
    ("doneTaskBkgColor", "#3f3f46"),
    ("doneTaskBorderColor", "#71717a"),
    ("critBkgColor", "#7f1d1d"),
    ("critBorderColor", "#f87171"),
    ("todayLineColor", "#f87171"),
    ("noteBkgColor", "#3a3520"),
    ("noteTextColor", "#f4f4f5"),
    ("noteBorderColor", "#a08c3a"),
    ("activationBkgColor", "#3f3f46"),
    ("activationBorderColor", "#71717a"),
    ("pieSectionTextColor", "#f4f4f5"),
    ("pieTitleTextColor", "#e4e4e7"),
    ("pieLegendTextColor", "#e4e4e7"),
    ("pieStrokeColor", "#18181b"),
    ("pieOuterStrokeColor", "#71717a"),
    ("pie1", "#4f63a0"),
    ("pie2", "#3c7a71"),
    ("pie3", "#846939"),
    ("pie4", "#7a4f8c"),
    ("pie5", "#9a4f5a"),
    ("pie6", "#4d7a3f"),
    ("pie7", "#3b6f96"),
    ("pie8", "#9a5e38"),
    ("pie9", "#5f5f9e"),
    ("pie10", "#677538"),
    ("pie11", "#8c4f77"),
    ("pie12", "#447584"),
    ("commitLabelColor", "#e4e4e7"),
    ("commitLabelBackground", "#27272a"),
    ("git0", "#4f63a0"),
    ("gitBranchLabel0", "#f4f4f5"),
    ("git1", "#3c7a71"),
    ("gitBranchLabel1", "#f4f4f5"),
    ("git2", "#846939"),
    ("gitBranchLabel2", "#f4f4f5"),
    ("git3", "#7a4f8c"),
    ("gitBranchLabel3", "#f4f4f5"),
    ("git4", "#9a4f5a"),
    ("gitBranchLabel4", "#f4f4f5"),
    ("git5", "#4d7a3f"),
    ("gitBranchLabel5", "#f4f4f5"),
    ("git6", "#3b6f96"),
    ("gitBranchLabel6", "#f4f4f5"),
    ("git7", "#9a5e38"),
    ("gitBranchLabel7", "#f4f4f5"),
    ("cScale0", "#4f63a0"),
    ("cScaleLabel0", "#f4f4f5"),
    ("cScale1", "#3b4a6b"),
    ("cScaleLabel1", "#f4f4f5"),
    ("cScale2", "#3f3f46"),
    ("cScaleLabel2", "#f4f4f5"),
    ("cScale3", "#3c7a71"),
    ("cScaleLabel3", "#f4f4f5"),
    ("cScale4", "#846939"),
    ("cScaleLabel4", "#f4f4f5"),
    ("cScale5", "#7a4f8c"),
    ("cScaleLabel5", "#f4f4f5"),
    ("cScale6", "#9a4f5a"),
    ("cScaleLabel6", "#f4f4f5"),
    ("cScale7", "#4d7a3f"),
    ("cScaleLabel7", "#f4f4f5"),
    ("cScale8", "#3b6f96"),
    ("cScaleLabel8", "#f4f4f5"),
    ("cScale9", "#9a5e38"),
    ("cScaleLabel9", "#f4f4f5"),
    ("cScale10", "#5f5f9e"),
    ("cScaleLabel10", "#f4f4f5"),
    ("cScale11", "#677538"),
    ("cScaleLabel11", "#f4f4f5"),
];

/// Tema escuro: superfícies zinco, texto claro, barras azuladas e cores de categoria em tons
/// médios com texto claro (contraste de pelo menos 4,5:1).
fn dark_variables() -> Value {
    let mut variables = serde_json::Map::new();
    variables.insert("darkMode".to_string(), json!(true));
    for (name, color) in DARK_COLORS {
        variables.insert((*name).to_string(), json!(color));
    }
    Value::Object(variables)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Um exemplo pequeno, com acento, de cada tipo suportado pelo merman no Orbit.
    const EXAMPLES: &[(&str, &str)] = &[
        ("flowchart", "flowchart TD\n    A[Início] --> B[Ação]"),
        ("sequence", "sequenceDiagram\n    Ana->>Bruno: Olá, tudo bem?\n    Note over Ana: Ideia\n    activate Bruno\n    Bruno-->>Ana: Certo\n    deactivate Bruno"),
        (
            "class",
            "classDiagram\n    class Animal {\n        +String nome\n    }\n    Animal <|-- Cão",
        ),
        (
            "state",
            "stateDiagram-v2\n    [*] --> Ociosidade\n    Ociosidade --> Ativo",
        ),
        ("er", "erDiagram\n    CLIENTE ||--o{ PEDIDO : faz"),
        (
            "gantt",
            "gantt\n    title Plano\n    dateFormat YYYY-MM-DD\n    section Fase\n    Construção :a1, 2026-01-01, 10d",
        ),
        ("pie", "pie title Vendas\n    \"Atrás\" : 30\n    \"Ação\" : 70"),
        ("mindmap", "mindmap\n  root((Projeto))\n    Ideias\n      Órbita"),
        (
            "gitGraph",
            "gitGraph\n   commit\n   branch develop\n   commit\n   checkout main\n   merge develop",
        ),
        ("journey", "journey\n    title Dia\n    section Manhã\n      Café: 5: Eu"),
        ("timeline", "timeline\n    title História\n    2024 : Início"),
    ];

    #[test]
    fn plain_text_stays_one_markdown_part() {
        let text = "# Título\n\n```rust\nfn main() {}\n```\n";
        assert_eq!(split_diagrams(text), vec![RawPart::Markdown(text.into())]);
        assert_eq!(split_diagrams(""), vec![RawPart::Markdown(String::new())]);
    }

    #[test]
    fn each_closed_mermaid_block_becomes_a_diagram() {
        let note = "Antes\n\n```mermaid\nflowchart TD\n    A --> B\n```\n\nMeio\n\n```mermaid\npie\n    \"x\" : 1\n```\nDepois\n";
        assert_eq!(
            split_diagrams(note),
            vec![
                RawPart::Markdown("Antes\n\n".into()),
                RawPart::Diagram {
                    code: "flowchart TD\n    A --> B".into(),
                    raw: "```mermaid\nflowchart TD\n    A --> B\n```\n".into(),
                },
                RawPart::Markdown("\nMeio\n\n".into()),
                RawPart::Diagram {
                    code: "pie\n    \"x\" : 1".into(),
                    raw: "```mermaid\npie\n    \"x\" : 1\n```\n".into(),
                },
                RawPart::Markdown("Depois\n".into()),
            ]
        );
    }

    #[test]
    fn info_word_is_case_insensitive_and_tilde_fences_count() {
        let note = "~~~MERMAID theme=dark\npie\n    \"x\" : 1\n~~~\n";
        assert_eq!(
            split_diagrams(note),
            vec![RawPart::Diagram {
                code: "pie\n    \"x\" : 1".into(),
                raw: note.into(),
            }]
        );
    }

    #[test]
    fn unclosed_empty_or_nested_blocks_stay_markdown() {
        let unclosed = "Texto\n```mermaid\nflowchart TD\n    A --> B\n";
        assert_eq!(
            split_diagrams(unclosed),
            vec![RawPart::Markdown(unclosed.into())]
        );
        let empty = "```mermaid\n\n```\n";
        assert_eq!(split_diagrams(empty), vec![RawPart::Markdown(empty.into())]);
        // Dentro de uma cerca mais longa é exemplo de código, não diagrama.
        let nested = "````md\n```mermaid\nflowchart TD\n    A --> B\n```\n````\n";
        assert_eq!(
            split_diagrams(nested),
            vec![RawPart::Markdown(nested.into())]
        );
    }

    #[test]
    fn crlf_notes_keep_raw_text_and_clean_code() {
        let note = "Antes\r\n```mermaid\r\nflowchart TD\r\n    A --> B\r\n```\r\nDepois\r\n";
        assert_eq!(
            split_diagrams(note),
            vec![
                RawPart::Markdown("Antes\r\n".into()),
                RawPart::Diagram {
                    code: "flowchart TD\n    A --> B".into(),
                    raw: "```mermaid\r\nflowchart TD\r\n    A --> B\r\n```\r\n".into(),
                },
                RawPart::Markdown("Depois\r\n".into()),
            ]
        );
    }

    #[test]
    fn every_type_draws_both_variants_without_foreign_objects() {
        assert_eq!(EXAMPLES.len(), 11);
        for (kind, code) in EXAMPLES {
            let Drawn { light, dark, .. } =
                draw_both(code).unwrap_or_else(|err| panic!("{kind}: {err:?}"));
            let dark = dark.unwrap_or_else(|| panic!("{kind}: no dark variant"));
            for svg in [&light, &dark] {
                assert!(svg.contains("<svg"), "{kind}");
                assert!(!svg.contains("<foreignObject"), "{kind}");
            }
            assert!(dark.to_ascii_lowercase().contains("#18181b"), "{kind}");
            assert_ne!(light, dark, "{kind}");
            let diagram = render(code).unwrap_or_else(|err| panic!("{kind}: {err}"));
            assert!(diagram.dark.is_some(), "{kind}");
            assert!(diagram.size.0 > 0.0 && diagram.size.1 > 0.0, "{kind}");
        }
    }

    #[test]
    fn front_matter_and_directives_are_left_to_merman() {
        let title = "---\ntitle: Vendas\n---\nsequenceDiagram\n    Ana->>Bruno: Olá";
        assert!(render(title).is_ok(), "{:?}", render(title).err());
        let directive = "%%{init: {\"theme\": \"neutral\"}}%%\nflowchart TD\n    A --> B";
        assert!(render(directive).is_ok(), "{:?}", render(directive).err());
    }

    #[test]
    fn flowchart_with_front_matter_title_draws_with_the_title_above() {
        // O merman pede `parity-svg` para o título de fluxograma; sem o front matter o desenho
        // sai com os temas do Orbit e o título vai para `Diagram.title`.
        let front = "---\ntitle: Vendas\n---\nflowchart TD\n    A[Início] --> B[Fim]";
        let diagram = render(front).unwrap();
        assert_eq!(diagram.title.as_deref(), Some("Vendas"));
        assert!(diagram.dark.is_some());
    }

    #[test]
    fn simplify_reads_the_title_and_drops_front_matter_and_directives() {
        let plain = "---\ntitle: Vendas\n---\nflowchart TD\n    A --> B";
        assert_eq!(
            simplify(plain),
            (
                "flowchart TD\n    A --> B".to_string(),
                Some("Vendas".to_string())
            )
        );
        let quoted = "---\ntitle: \"Vendas do ano\"\n---\nflowchart TD\n    A --> B";
        assert_eq!(simplify(quoted).1.as_deref(), Some("Vendas do ano"));
        let colon = "---\ntitle: \"Preço: 10\"\n---\nflowchart TD\n    A --> B";
        assert_eq!(simplify(colon).1.as_deref(), Some("Preço: 10"));
        let no_title = "---\nconfig:\n  theme: forest\n---\nflowchart TD\n    A --> B";
        assert_eq!(
            simplify(no_title),
            ("flowchart TD\n    A --> B".to_string(), None)
        );
    }

    #[test]
    fn simplify_keeps_text_without_front_matter_closing_or_edges() {
        let no_close = "---\ntitle: Vendas\nflowchart TD\n    A --> B";
        assert_eq!(simplify(no_close), (no_close.to_string(), None));
        let edge = "flowchart TD\n    A --- B";
        assert_eq!(simplify(edge), (edge.to_string(), None));
        let edge_after_front = "---\ntitle: X\n---\nflowchart TD\n    A --- B";
        assert_eq!(
            simplify(edge_after_front),
            (
                "flowchart TD\n    A --- B".to_string(),
                Some("X".to_string())
            )
        );
    }

    #[test]
    fn simplify_removes_multi_line_init_and_wrap_directives() {
        let init = "%%{init: {\n  \"theme\": \"forest\"\n}}%%\nflowchart TD\n    A --> B";
        assert_eq!(
            simplify(init),
            ("flowchart TD\n    A --> B".to_string(), None)
        );
        let wrap = "%%{wrap}%%\nflowchart TD\n    A --> B";
        assert_eq!(simplify(wrap).0, "flowchart TD\n    A --> B");
        let other = "%%{foo: 1}%%\nflowchart TD\n    A --> B";
        assert_eq!(simplify(other).0, other);
    }

    #[test]
    fn class_v2_and_state_variants_are_accepted() {
        assert!(render("classDiagram-v2\n    class Animal\n    Animal <|-- Cão").is_ok());
        assert!(render("stateDiagram\n    [*] --> Ociosidade").is_ok());
        assert!(render("stateDiagram-v2\n    [*] --> Ociosidade").is_ok());
    }

    #[test]
    fn light_only_diagram_has_no_dark_variant() {
        let light = Ok("<svg>claro</svg>".to_string());
        let (svg, dark) = resolve(light, Err(Failure::CustomStyle)).unwrap();
        assert_eq!(svg, "<svg>claro</svg>");
        assert!(dark.is_none());
        let failed = resolve(Err(Failure::CustomStyle), Ok("<svg/>".into()));
        assert!(matches!(failed, Err(Failure::CustomStyle)));
    }

    #[test]
    fn broken_source_is_an_error() {
        assert!(render("flowchart TD\n A[Início --> B").is_err());
    }

    #[test]
    fn unsupported_type_gets_a_friendly_message() {
        let err = render("xychart-beta\n    title \"Vendas\"\n    bar [1, 2]").unwrap_err();
        assert_eq!(
            err,
            "O tipo de diagrama \"xychart\" ainda não é suportado na prévia."
        );
        assert!(!err.contains("Cargo") && !err.contains("feature"));
    }

    #[test]
    fn init_theme_diagram_draws_with_the_orbit_themes() {
        let diagram =
            render("%%{init: {\"theme\": \"dark\"}}%%\nclassDiagram\n    class Animal").unwrap();
        assert!(diagram.dark.is_some());
        assert!(diagram.title.is_none());
    }

    fn pixels_of(handle: &image::Handle) -> (u32, u32, Vec<u8>) {
        match handle {
            image::Handle::Rgba {
                width,
                height,
                pixels,
                ..
            } => (*width, *height, pixels.to_vec()),
            _ => panic!("raster handle is RGBA"),
        }
    }

    fn wide_flowchart() -> String {
        let mut code = String::from("flowchart LR");
        for i in 0..40 {
            code.push_str(&format!(
                "\n    N{i}[Etapa {i}] --> N{}[Etapa {}]",
                i + 1,
                i + 1
            ));
        }
        code
    }

    #[test]
    fn raster_has_the_physical_size_of_each_scale() {
        let diagram = render("flowchart TD\n    A[Início] --> B[Fim]").unwrap();
        for scale in [1.0_f32, 1.5, 2.0] {
            let picture = picture(&diagram, true, scale).unwrap();
            assert_eq!(picture.tiles.len(), 1);
            let (w, h, _) = pixels_of(&picture.tiles[0].handle);
            assert_eq!(w, (picture.size.0 * scale).round() as u32, "scale {scale}");
            assert_eq!(h, (picture.size.1 * scale).round() as u32, "scale {scale}");
        }
    }

    #[test]
    fn plan_keeps_natural_size_and_full_scale_within_the_limits() {
        // Diagrama normal: tamanho natural e 2x.
        let normal = plan(2.0, (196.0, 162.0));
        assert_eq!(normal.logical, (196.0, 162.0));
        assert_eq!(normal.physical, (392, 324));
        assert_eq!(normal.factor, 2.0);
        // Fluxo muito largo (41 nós): natural e 2x, sem encolher.
        let wide = plan(2.0, (6000.0, 29.0));
        assert_eq!(wide.logical, (6000.0, 29.0));
        assert_eq!(wide.physical, (12000, 58));
        assert_eq!(wide.factor, 2.0);
        // Muito alto: o lado maior cabe em 32768 sem perder a escala.
        let tall = plan(2.0, (100.0, 10000.0));
        assert_eq!(tall.physical, (200, 20000));
        assert_eq!(tall.factor, 2.0);
    }

    #[test]
    fn plan_lowers_the_scale_before_the_logical_size_and_never_upscales() {
        // 41616 x 2364 natural: a largura passa de 16384 lógicos (display_size).
        let (w, h, _) = display_size((41616.0, 2364.0), COLUMN_WIDTH);
        assert!((w - 16384.0).abs() < 0.5);
        let p = plan(2.0, (w, h));
        let (pw, ph) = (p.physical.0 as f32, p.physical.1 as f32);
        assert!(pw * ph <= MAX_PHYSICAL_AREA);
        assert_eq!(
            p.logical,
            (w, h),
            "logical size is kept while the scale can drop"
        );
        assert!(p.factor >= 1.0 && p.factor < 2.0);
        // Área acima do limite mesmo a 1x: encolhe o tamanho lógico, sem esticar.
        let huge = plan(2.0, (16384.0, 16384.0));
        assert!(huge.logical.0 < 16384.0);
        assert_eq!(huge.factor, huge.physical.0 as f32 / huge.logical.0);
        assert!(huge.factor >= 1.0 - 1e-3);
        assert!((huge.physical.0 as f32) * (huge.physical.1 as f32) <= MAX_PHYSICAL_AREA);
    }

    #[test]
    fn wide_flowchart_is_drawn_in_tiles_that_add_up() {
        let diagram = render(&wide_flowchart()).unwrap();
        let picture = picture(&diagram, true, 2.0).unwrap();
        assert!(picture.tiles.len() > 1, "wide image is split");
        for tile in &picture.tiles {
            let (w, h, _) = pixels_of(&tile.handle);
            assert!(w <= TILE_PHYSICAL && h <= TILE_PHYSICAL);
        }
        // Os pedaços de cada linha (mesmo y, na ordem) somam a largura; as linhas somam a altura.
        let mut rows: Vec<(f32, f32, f32)> = Vec::new();
        for tile in &picture.tiles {
            match rows.last_mut() {
                Some(row) if row.0 == tile.y => row.1 += tile.size.0,
                _ => rows.push((tile.y, tile.size.0, tile.size.1)),
            }
        }
        for (_, width, _) in &rows {
            assert!((width - picture.size.0).abs() < 0.01);
        }
        let height: f32 = rows.iter().map(|row| row.2).sum();
        assert!((height - picture.size.1).abs() < 0.01);
    }

    #[test]
    fn raster_is_not_blank_and_has_text_pixels() {
        let labelled = render("flowchart TD\n    A[Início]").unwrap();
        let empty = render("flowchart TD\n    A[ ]").unwrap();
        let (lw, lh, labelled_pixels) =
            pixels_of(&picture(&labelled, true, 1.0).unwrap().tiles[0].handle);
        let (ew, eh, empty_pixels) =
            pixels_of(&picture(&empty, true, 1.0).unwrap().tiles[0].handle);
        assert!(labelled_pixels.chunks(4).any(|px| px[3] > 0));
        assert_eq!(labelled_pixels.len(), (lw * lh * 4) as usize);
        assert_eq!(empty_pixels.len(), (ew * eh * 4) as usize);
        // Sem nenhuma fonte instalada (CI sem fontes) o texto não sai; a comparação só vale com fontes.
        if !fonts().is_empty() {
            assert_ne!(labelled_pixels, empty_pixels);
        }
    }

    #[test]
    fn dark_picture_of_a_card_diagram_is_the_light_svg_on_a_narrower_column() {
        let mut diagram = render("flowchart TD\n    A --> B").unwrap();
        diagram.dark = None;
        let picture = picture(&diagram, false, 1.0).unwrap();
        assert!(picture.card);
        assert!(picture.size.0 <= COLUMN_WIDTH - 2.0 * CARD_PADDING);
    }

    #[test]
    fn picture_handle_id_stays_the_same_across_clones() {
        let diagram = render("flowchart TD\n    A --> B").unwrap();
        let picture = picture(&diagram, true, 1.0).unwrap();
        let handle = &picture.tiles[0].handle;
        assert_eq!(handle.clone().id(), handle.clone().id());
        assert_eq!(handle.id(), handle.clone().id());
    }

    fn face(family: &str, monospaced: bool, normal: bool) -> FaceName {
        FaceName {
            family: family.to_string(),
            monospaced,
            normal,
        }
    }

    #[test]
    fn fallback_prefers_an_installed_readable_family_in_order() {
        let faces = vec![
            face("Noto Color Emoji", false, true),
            face("DejaVu Sans", false, true),
            face("Liberation Sans", false, true),
        ];
        assert_eq!(fallback_sans(&faces).as_deref(), Some("Liberation Sans"));
        let only_dejavu = vec![
            face("Noto Color Emoji", false, true),
            face("DejaVu Sans", false, true),
        ];
        assert_eq!(fallback_sans(&only_dejavu).as_deref(), Some("DejaVu Sans"));
    }

    #[test]
    fn fallback_skips_emoji_symbol_icon_math_monospace_and_styled_faces() {
        let faces = vec![
            face("Noto Color Emoji", false, true),
            face("Symbols Nerd Font", false, true),
            face("Font Awesome Icon", false, true),
            face("Latin Modern Math", false, true),
            face("DejaVu Sans Mono", true, true),
            face("Some Italic Face", false, false),
            face("Readable Serif", false, true),
        ];
        assert_eq!(fallback_sans(&faces).as_deref(), Some("Readable Serif"));
    }

    #[test]
    fn fallback_takes_the_first_family_when_nothing_else_fits() {
        let faces = vec![
            face("Noto Color Emoji", false, true),
            face("Code", true, true),
        ];
        assert_eq!(fallback_sans(&faces).as_deref(), Some("Noto Color Emoji"));
        assert_eq!(fallback_sans(&[]), None);
    }

    #[test]
    fn display_size_fits_shrinks_or_scrolls_within_16384() {
        assert_eq!(display_size((400.0, 200.0), 796.0), (400.0, 200.0, false));
        let (w, h, scrolls) = display_size((1200.0, 600.0), 796.0);
        assert!((w - 796.0).abs() < 0.01 && (h - 398.0).abs() < 0.01 && !scrolls);
        let (w, h, scrolls) = display_size((2000.0, 300.0), 796.0);
        assert!((w - 2000.0).abs() < 0.01 && (h - 300.0).abs() < 0.01 && scrolls);
        // Mais largo que 16384 px lógicos: encolhe até esse lado, com rolagem.
        let (w, h, scrolls) = display_size((41616.0, 2364.0), 796.0);
        assert!((w - 16384.0).abs() < 0.01 && (h - 930.4).abs() < 0.5 && scrolls);
        // Alto e dentro do limite: tamanho natural.
        let (w, h, scrolls) = display_size((100.0, 10000.0), 796.0);
        assert!((h - 10000.0).abs() < 0.01 && (w - 100.0).abs() < 0.01 && !scrolls);
    }
}
