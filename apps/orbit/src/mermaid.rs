//! `mermaid` diagrams in the Markdown preview. merman (pure Rust, no network) turns each
//! ```` ```mermaid ```` block into SVG, and resvg into pixels. One background worker does all of
//! it; the interface only receives finished images.
//!
//! Notes are untrusted input: diagrams never load files or embedded images, and source size, SVG
//! size, drawing time and raster memory are all bounded.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{mpsc as queue, Arc, Mutex, OnceLock};
use std::time::Duration;

use iced::futures::channel::mpsc;
use iced::widget::image;
use merman::theme::Color;
use merman::{MermaidConfig, OperationControl, RenderError, Renderer};
use resvg::{tiny_skia, usvg};
use serde_json::{json, Value};

use crate::file_preview::{parse_svg_with, MAX_SVG_BYTES};
use crate::i18n::{tr, trf};
use crate::note_cells::{is_closing_fence, opening_fence};

/// Smallest scale used to shrink a diagram into the column; below it the diagram scrolls.
const MIN_FIT_SCALE: f32 = 0.5;
const FONT: &str = "Arial, sans-serif";
/// Column width of the Markdown preview: 860 px minus the 32 px padding on both sides.
pub const COLUMN_WIDTH: f32 = 796.0;
/// Padding of the light card that holds a light diagram in a dark preview.
pub const CARD_PADDING: f32 = 8.0;
/// Raster scale over the logical size. The app does not know the window scale factor, so it uses
/// 2 (sharp text on 1x and 2x screens).
pub const PICTURE_SCALE: f32 = 2.0;
/// Raster limits in physical pixels: longest side and total area (memory is what costs).
const MAX_PHYSICAL_SIDE: f32 = 32768.0;
const MAX_PHYSICAL_AREA: f32 = 24_000_000.0;
/// Longest side of a diagram in logical pixels (natural size, not shrunk up to here).
const MAX_LOGICAL_SIDE: f32 = 16384.0;
/// Longest side of each raster tile. Above 2048 iced splits the image into atlas fragments
/// (vendor/iced_wgpu/src/image/atlas.rs:220); 2048 px tiles avoid that path.
const TILE_PHYSICAL: u32 = 2048;
/// Largest `mermaid` block that is drawn; a longer one stays as code.
pub const MAX_BLOCK_BYTES: usize = 64 * 1024;
/// Diagrams drawn in one note; the others stay as code.
pub const MAX_DIAGRAMS: usize = 100;
/// Time merman gets for one diagram, all variants included.
const DRAW_TIMEOUT: Duration = Duration::from_secs(10);
/// Memory all open previews may hold in diagrams (pixels plus SVG text).
const MEMORY_BUDGET: usize = 256 * 1024 * 1024;
/// Up to this much memory diagrams get the requested scale; past it they are drawn at 1x, so
/// that a long note still shows all of them.
const SHARP_BUDGET: usize = MEMORY_BUDGET / 2;
/// merman error code for a diagram type it does not know or does not draw.
const UNSUPPORTED_CODE: &str = "merman.parse.unsupported_diagram";
/// Part of merman's message when a drawing needs the `parity-svg` feature, which Orbit does not
/// enable: it happens with a diagram's own style (theme, `%%{init}`), outside `native-compact`.
const PARITY_MARKER: &str = "`parity-svg`";

/// A piece of the note: Markdown text, or a `mermaid` block with its code and original text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawPart {
    Markdown(String),
    Diagram { code: String, raw: String },
}

/// A drawn diagram, as SVG. `dark` is `None` when only the light theme could be drawn (for
/// example with the author's own `%%{init}`): a dark preview shows the light one on a light card.
#[derive(Debug, Clone)]
pub struct Diagram {
    pub light: String,
    pub dark: Option<String>,
    /// Natural size in px (width, height).
    pub size: (f32, f32),
    /// Front matter `title:`, when the code was drawn without its front matter (see `simplify`).
    pub title: Option<String>,
}

/// Splits the note at its closed, non-empty `mermaid` blocks. Without diagrams the whole text
/// comes back as one part.
pub fn split_diagrams(source: &str) -> Vec<RawPart> {
    let mut out = Vec::new();
    let mut markdown_buf = String::new();
    let mut lines = source.split_inclusive('\n');

    while let Some(line) = lines.next() {
        let Some((fence, info)) = opening_fence(line) else {
            markdown_buf.push_str(line);
            continue;
        };
        // Collect the block up to its closing fence (or the end of the note).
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

/// Draws the diagram as SVG. A syntax error or a merman panic becomes `Err`; a dark theme that
/// cannot be drawn, or is too large, leaves only the light one.
#[cfg(test)]
pub fn render(code: &str) -> Result<Diagram, String> {
    render_with(code, &OperationControl::new())
}

fn render_with(code: &str, control: &OperationControl) -> Result<Diagram, String> {
    if code.len() > MAX_BLOCK_BYTES {
        return Err(trf(
            "O diagrama passa de {limit} KB e não é desenhado na prévia.",
            &[("limit", &(MAX_BLOCK_BYTES / 1024))],
        ));
    }
    let control = control.child().with_deadline(DRAW_TIMEOUT);
    let drawn = catch_unwind(AssertUnwindSafe(|| draw_both(code, &control)))
        .map_err(|_| tr("Erro interno ao desenhar o diagrama.").to_string())?
        .map_err(|failure| failure.message())?;
    let size = parse_svg_with(&drawn.light, &svg_options())?;
    Ok(Diagram {
        light: drawn.light,
        dark: drawn.dark.filter(|svg| svg.len() <= MAX_SVG_BYTES),
        size,
        title: drawn.title,
    })
}

/// A diagram to draw: without `drawn` merman makes the SVG now; with it only the raster changes
/// (theme switch). `light` and `scale` say which picture is wanted.
#[derive(Debug, Clone)]
pub struct Request {
    pub code: String,
    pub drawn: Option<(Diagram, Arc<Allowance>)>,
    pub light: bool,
    pub scale: f32,
}

/// Result of a request: the SVG and the picture, ready to show.
#[derive(Debug, Clone)]
pub struct Done {
    pub code: String,
    pub light: bool,
    pub scale: f32,
    pub result: Result<(Diagram, Picture), String>,
}

/// A rasterized picture, ready for the `image` widget: logical size, whether it scrolls
/// sideways, whether it is the light card of a dark theme, the variant and the tiles.
#[derive(Debug, Clone)]
pub struct Picture {
    pub tiles: Vec<Tile>,
    pub size: (f32, f32),
    pub scrolls: bool,
    pub card: bool,
    pub light: bool,
    /// Share of the memory budget, given back when the last clone goes away.
    pub allowance: Arc<Allowance>,
}

/// A raster tile: its handle, and its logical position and size inside the picture.
#[derive(Debug, Clone)]
pub struct Tile {
    pub handle: image::Handle,
    pub y: f32,
    pub size: (f32, f32),
}

/// Memory shared by the diagrams of every open preview.
#[derive(Debug, Default)]
struct Budget(Mutex<usize>);

impl Budget {
    fn used(&self) -> std::sync::MutexGuard<'_, usize> {
        self.0.lock().unwrap_or_else(|err| err.into_inner())
    }

    /// Reserves room for `diagram`: at `scale` while there is plenty, at 1x after that, `None`
    /// when the budget is spent. The room fits both variants, so a theme switch reuses it.
    fn reserve(self: &Arc<Self>, diagram: &Diagram, scale: f32) -> Option<Allowance> {
        let (w, h, _) = display_size(diagram.size, COLUMN_WIDTH);
        let text = diagram.light.len() + diagram.dark.as_ref().map_or(0, String::len);
        let mut used = self.used();
        for (scale, limit) in [(scale, SHARP_BUDGET), (1.0, MEMORY_BUDGET)] {
            let (pw, ph) = plan(scale, (w, h)).physical;
            let bytes = pw as usize * ph as usize * 4 + text;
            if *used + bytes <= limit {
                *used += bytes;
                return Some(Allowance {
                    budget: self.clone(),
                    bytes,
                    scale,
                });
            }
        }
        None
    }
}

/// Part of the memory budget held by one diagram, and the scale it was granted.
#[derive(Debug)]
pub struct Allowance {
    budget: Arc<Budget>,
    bytes: usize,
    scale: f32,
}

impl Drop for Allowance {
    fn drop(&mut self) {
        let mut used = self.budget.used();
        *used = used.saturating_sub(self.bytes);
    }
}

fn budget() -> &'static Arc<Budget> {
    static BUDGET: OnceLock<Arc<Budget>> = OnceLock::new();
    BUDGET.get_or_init(Arc::default)
}

/// Keeps a batch of drawings wanted. Dropping it (preview closed, theme switched) skips what is
/// still queued and stops the drawing in progress.
#[derive(Debug)]
pub struct WorkHandle(OperationControl);

impl Drop for WorkHandle {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

struct Batch {
    requests: Vec<Request>,
    control: OperationControl,
    results: mpsc::UnboundedSender<Done>,
}

/// The only drawing thread, shared by every preview. `None` when it could not be started.
fn worker() -> Option<&'static queue::Sender<Batch>> {
    static WORKER: OnceLock<Option<queue::Sender<Batch>>> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            let (tx, rx) = queue::channel::<Batch>();
            std::thread::Builder::new()
                .name("orbit-mermaid".into())
                .spawn(move || {
                    for batch in rx {
                        run(batch);
                    }
                })
                .ok()
                .map(|_| tx)
        })
        .as_ref()
}

/// Draws one request after the other until the batch is no longer wanted.
fn run(batch: Batch) {
    for request in &batch.requests {
        if batch.control.is_cancelled() {
            return;
        }
        let done = work(request, &batch.control);
        if batch.control.is_cancelled() || batch.results.unbounded_send(done).is_err() {
            return;
        }
    }
}

/// Queues the requests on the background worker; each result arrives as soon as it is ready. A
/// panic becomes an `Err` for that request; without a worker every request gets an `Err`.
pub fn start(requests: Vec<Request>) -> (WorkHandle, mpsc::UnboundedReceiver<Done>) {
    let (results, rx) = mpsc::unbounded();
    let control = OperationControl::new();
    let handle = WorkHandle(control.clone());
    let batch = Batch {
        requests,
        control,
        results,
    };
    let rejected = match worker() {
        Some(worker) => worker.send(batch).err().map(|err| err.0),
        None => Some(batch),
    };
    if let Some(batch) = rejected {
        for request in batch.requests {
            let _ = batch.results.unbounded_send(Done {
                code: request.code,
                light: request.light,
                scale: request.scale,
                result: Err(tr("O desenho do diagrama foi interrompido.").to_string()),
            });
        }
    }
    (handle, rx)
}

fn work(request: &Request, control: &OperationControl) -> Done {
    let result = catch_unwind(AssertUnwindSafe(
        || -> Result<(Diagram, Picture), String> {
            let (diagram, allowance) = match &request.drawn {
                Some((diagram, allowance)) => (diagram.clone(), allowance.clone()),
                None => {
                    let diagram = render_with(&request.code, control)?;
                    let allowance = budget().reserve(&diagram, request.scale).ok_or_else(|| {
                        tr("Os diagramas abertos já usam toda a memória reservada para a prévia.")
                            .to_string()
                    })?;
                    (diagram, Arc::new(allowance))
                }
            };
            let picture = picture_with(&diagram, request.light, allowance, control)?;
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

/// Picture of the diagram at `scale`, outside the shared budget.
#[cfg(test)]
pub fn picture(diagram: &Diagram, light: bool, scale: f32) -> Result<Picture, String> {
    let allowance = Arc::<Budget>::default().reserve(diagram, scale).unwrap();
    picture_with(
        diagram,
        light,
        Arc::new(allowance),
        &OperationControl::new(),
    )
}

/// Picture of the diagram in the wanted variant. Without a dark version, the dark theme uses the
/// light one inside a light card, in a slightly narrower column.
fn picture_with(
    diagram: &Diagram,
    light: bool,
    allowance: Arc<Allowance>,
    control: &OperationControl,
) -> Result<Picture, String> {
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
    let plan = plan(allowance.scale, (w, h));
    let tiles = raster(svg, plan, control)?;
    Ok(Picture {
        tiles,
        size: plan.logical,
        scrolls,
        card,
        light,
        allowance,
    })
}

/// Raster plan: final logical size, physical size, and physical pixels per logical pixel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plan {
    pub logical: (f32, f32),
    pub physical: (u32, u32),
    pub factor: f32,
}

/// Chooses the raster: the natural logical size at `scale`, unless the limits ask for less. The
/// scale drops first (down to 1); only below 1 does the logical size shrink, so the picture is
/// never stretched past its own pixels. Sizes that are not finite count as 1 px.
pub fn plan(scale: f32, logical: (f32, f32)) -> Plan {
    let at_least_one = |value: f32| {
        if value.is_finite() {
            value.max(1.0)
        } else {
            1.0
        }
    };
    let (lw, lh) = (at_least_one(logical.0), at_least_one(logical.1));
    let longest = lw.max(lh);
    let cap = (MAX_PHYSICAL_SIDE / longest).min((MAX_PHYSICAL_AREA / (lw * lh)).sqrt());
    let mut k = at_least_one(scale);
    let mut logical = (lw, lh);
    if k > cap {
        k = cap.max(1.0);
    }
    if cap < 1.0 {
        logical = (lw * cap, lh * cap);
        k = 1.0;
    }
    // Rounding can exceed the area by a pixel: lower the scale (or, at 1x, the logical size)
    // until it fits.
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

/// SVG options for diagrams. Image links are never followed: the default resolver opens local
/// (and, on Windows, network) paths, and the text of a note must not read files.
fn svg_options() -> usvg::Options<'static> {
    usvg::Options {
        fontdb: fonts(),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..usvg::Options::default()
    }
}

/// Rasterizes the SVG in tiles of up to `TILE_PHYSICAL` px. Each tile is drawn straight into its
/// own pixmap (no copy of the whole picture) and becomes an `image` handle made once.
fn raster(svg: &str, plan: Plan, control: &OperationControl) -> Result<Vec<Tile>, String> {
    let options = svg_options();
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
            if control.is_cancelled() {
                return Err(tr("O desenho do diagrama foi interrompido.").to_string());
            }
            let tw = TILE_PHYSICAL.min(pw - x0);
            let mut pixmap = tiny_skia::Pixmap::new(tw, th)
                .ok_or_else(|| tr("Erro interno ao desenhar o diagrama.").to_string())?;
            let transform =
                tiny_skia::Transform::from_row(sx, 0.0, 0.0, sy, -(x0 as f32), -(y0 as f32));
            resvg::render(&tree, transform, &mut pixmap.as_mut());
            // The pixmap is premultiplied; iced images expect straight RGBA.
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

/// System fonts, read once on the drawing thread. Without Arial (on Linux, for example) fontdb's
/// `sans-serif` still points to Arial and the text disappears, so another installed family
/// becomes the sans-serif (`fallback_sans`). Without any font the text is not drawn (no panic).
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

/// An installed family, with what `fallback_sans` needs to know about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FaceName {
    pub family: String,
    pub monospaced: bool,
    pub normal: bool,
}

/// Readable sans-serif families, in order of preference (when installed).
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

/// Sans-serif family when Arial is not installed: the first preferred one that exists; else the
/// first normal, non-monospaced family not named after emoji, symbols, icons or math; else the
/// first of all. `None` only without any family.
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

/// Size at which the diagram is drawn in a column of `column_width` px: natural when it fits;
/// shrunk when the scale stays at 0.5 or more; natural with sideways scrolling otherwise. No side
/// ever exceeds `MAX_LOGICAL_SIDE`. Returns (width, height, scrolls sideways).
pub fn display_size(size: (f32, f32), column_width: f32) -> (f32, f32, bool) {
    let (w, h) = size;
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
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

/// Why a diagram was not drawn.
#[derive(Debug)]
enum Failure {
    /// A diagram type merman does not know or does not draw (`xychart-beta`...).
    Unsupported(String),
    /// The diagram's own style (theme, `%%{init}`) needs the `parity-svg` feature.
    CustomStyle,
    /// Stopped by the time limit, or because the preview no longer wants it.
    Interrupted,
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
            Failure::Interrupted => tr("O diagrama demorou demais para ser desenhado.").to_string(),
            Failure::Other(text) => text.clone(),
        }
    }
}

/// The code's SVG in both variants, with the front matter title when the code had to be
/// simplified.
struct Drawn {
    light: String,
    dark: Option<String>,
    title: Option<String>,
}

/// Draws with Orbit's themes. When either variant needs `parity-svg` because of the diagram's own
/// style (front matter `config:`, `%%{init}%%`), both are redone from the simplified code; with
/// nothing to remove, the light one stands and the dark one becomes `None`.
fn draw_both(code: &str, control: &OperationControl) -> Result<Drawn, Failure> {
    let light = draw_light(code, control);
    let dark = draw_dark(code, control);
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
    let light = draw_light(&simplified, control)?;
    Ok(Drawn {
        light,
        dark: draw_dark(&simplified, control).ok(),
        title,
    })
}

/// The light variant stands or fails; the dark one becomes `None` when it cannot be drawn.
fn resolve(
    light: Result<String, Failure>,
    dark: Result<String, Failure>,
) -> Result<(String, Option<String>), Failure> {
    let light = light?;
    Ok((light, dark.ok()))
}

/// The code without its front matter and `%%{init}%%`, `%%{initialize}%%` and `%%{wrap}%%`
/// directives (on one line or several), so that it is drawn with Orbit's themes. Also returns the
/// front matter `title:`. Only a `---` on the first line opens front matter; without a closing
/// `---` nothing changes.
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

fn draw_light(code: &str, control: &OperationControl) -> Result<String, Failure> {
    draw(
        code,
        site_config("default", json!({ "fontFamily": FONT })),
        None,
        control,
    )
}

/// Orbit's own dark theme (`base`). The types `base` cannot draw in `native-compact` (class,
/// state, er, mindmap) use the `default` theme with the same colors, plus the variables that
/// theme uses for nodes and category colors.
fn draw_dark(code: &str, control: &OperationControl) -> Result<String, Failure> {
    draw(
        code,
        site_config("base", dark_variables()),
        Some("#18181b"),
        control,
    )
    .or_else(|_| {
        draw(
            code,
            site_config("default", default_dark_variables()),
            Some("#18181b"),
            control,
        )
    })
}

/// `default` theme variables for the dark variant: nodes, class text, arrows, category colors.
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

fn draw(
    code: &str,
    config: MermaidConfig,
    background: Option<&str>,
    control: &OperationControl,
) -> Result<String, Failure> {
    let mut builder = Renderer::builder().with_site_config(config);
    if let Some(color) = background {
        let color = Color::parse(color).map_err(|err| Failure::Other(err.to_string()))?;
        builder = builder.with_background(color);
    }
    let renderer = builder
        .build()
        .map_err(|err| Failure::Other(err.to_string()))?;
    // A child keeps one variant's terminal error away from the next; it still sees the deadline
    // and the cancellation.
    match renderer.render_svg_with(code, renderer.default_svg_request(), control.child()) {
        Ok(output) => Ok(output.svg().to_string()),
        Err(err) => Err(classify(&err)),
    }
}

fn classify(err: &RenderError) -> Failure {
    if matches!(err, RenderError::Cancelled(_)) {
        return Failure::Interrupted;
    }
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

/// Dark theme: zinc surfaces, light text, bluish bars, and mid-tone category colors under light
/// text (contrast of at least 4.5:1).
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

    /// A small example, with accents, of each type Orbit draws.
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
        // Inside a longer fence it is a code sample, not a diagram.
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
            let Drawn { light, dark, .. } = draw_both(code, &OperationControl::new())
                .unwrap_or_else(|err| panic!("{kind}: {err:?}"));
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
        // merman needs `parity-svg` for a flowchart title; without the front matter the drawing
        // uses Orbit's themes and the title goes to `Diagram.title`.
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
        // Ordinary diagram: natural size at 2x.
        let normal = plan(2.0, (196.0, 162.0));
        assert_eq!(normal.logical, (196.0, 162.0));
        assert_eq!(normal.physical, (392, 324));
        assert_eq!(normal.factor, 2.0);
        // Very wide flowchart (41 nodes): natural size at 2x, not shrunk.
        let wide = plan(2.0, (6000.0, 29.0));
        assert_eq!(wide.logical, (6000.0, 29.0));
        assert_eq!(wide.physical, (12000, 58));
        assert_eq!(wide.factor, 2.0);
        // Very tall: the longest side fits in 32768 without losing scale.
        let tall = plan(2.0, (100.0, 10000.0));
        assert_eq!(tall.physical, (200, 20000));
        assert_eq!(tall.factor, 2.0);
    }

    #[test]
    fn plan_lowers_the_scale_before_the_logical_size_and_never_upscales() {
        // 41616 x 2364 natural: the width exceeds 16384 logical px (display_size).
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
        // Area over the limit even at 1x: the logical size shrinks, nothing is stretched.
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
        // Tiles of a row (same y, in order) add up to the width; the rows add up to the height.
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
        // Without any installed font (bare CI) no text is drawn, so only compare when there are fonts.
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
        // Wider than 16384 logical px: shrunk to that side, with scrolling.
        let (w, h, scrolls) = display_size((41616.0, 2364.0), 796.0);
        assert!((w - 16384.0).abs() < 0.01 && (h - 930.4).abs() < 0.5 && scrolls);
        // Tall and within the limit: natural size.
        let (w, h, scrolls) = display_size((100.0, 10000.0), 796.0);
        assert!((h - 10000.0).abs() < 0.01 && (w - 100.0).abs() < 0.01 && !scrolls);
    }

    fn is_blank(tiles: &[Tile]) -> bool {
        tiles.iter().all(|tile| {
            let (_, _, pixels) = pixels_of(&tile.handle);
            pixels.chunks(4).all(|px| px[3] == 0)
        })
    }

    #[test]
    fn image_links_never_load_files_or_embedded_data() {
        let file = std::env::temp_dir().join(format!("orbit-{}.svg", uuid::Uuid::new_v4()));
        let red = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="20" height="20" fill="red"/></svg>"#;
        std::fs::write(&file, red).unwrap();
        let path = file.display().to_string();
        let data = "data:image/svg+xml;utf8,".to_string()
            + &red
                .replace('<', "%3C")
                .replace('>', "%3E")
                .replace('"', "'");
        let small = plan(1.0, (20.0, 20.0));
        let control = OperationControl::new();
        for href in [path.as_str(), data.as_str()] {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><image href="{href}" width="20" height="20"/></svg>"#
            );
            // usvg's default options do load it, so a blank picture proves the link was refused.
            let default = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
            assert!(default.root().has_children(), "{href}");
            let safe = usvg::Tree::from_str(&svg, &svg_options()).unwrap();
            assert!(!safe.root().has_children(), "{href}");
            assert!(is_blank(&raster(&svg, small, &control).unwrap()), "{href}");
        }
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn oversized_blocks_are_not_drawn() {
        let code = format!(
            "flowchart TD\n    A --> B\n%% {}",
            "x".repeat(MAX_BLOCK_BYTES)
        );
        let err = render(&code).unwrap_err();
        assert!(err.contains("64 KB"), "{err}");
    }

    #[test]
    fn sizes_that_are_not_finite_stay_bounded() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(display_size((bad, 10.0), COLUMN_WIDTH), (0.0, 0.0, false));
            assert_eq!(display_size((10.0, bad), COLUMN_WIDTH), (0.0, 0.0, false));
            assert_eq!(plan(bad, (bad, bad)).physical, (1, 1));
            assert_eq!(plan(2.0, (10.0, bad)).physical, (20, 2));
        }
    }

    #[test]
    fn budget_lowers_the_scale_then_refuses_and_is_given_back() {
        let budget = Arc::<Budget>::default();
        let diagram = Diagram {
            light: String::new(),
            dark: None,
            size: (700.0, 1000.0),
            title: None,
        };
        let mut held = Vec::new();
        while let Some(allowance) = budget.reserve(&diagram, 2.0) {
            held.push(allowance);
        }
        assert!(*budget.used() <= MEMORY_BUDGET);
        assert_eq!(held.first().unwrap().scale, 2.0);
        assert_eq!(held.last().unwrap().scale, 1.0);
        held.clear();
        assert_eq!(*budget.used(), 0);
        assert!(budget.reserve(&diagram, 2.0).is_some());
    }

    #[test]
    fn dropped_work_is_not_drawn() {
        let request = Request {
            code: "flowchart TD\n    A --> B".into(),
            drawn: None,
            light: true,
            scale: 1.0,
        };
        let batch = |control: &OperationControl| {
            let (results, rx) = mpsc::unbounded();
            let batch = Batch {
                requests: vec![request.clone(), request.clone()],
                control: control.clone(),
                results,
            };
            (batch, rx)
        };
        let control = OperationControl::new();
        let (wanted, mut rx) = batch(&control);
        run(wanted);
        assert!(matches!(rx.try_recv(), Ok(done) if done.result.is_ok()));

        let (stale, mut rx) = batch(&control);
        drop(WorkHandle(control.clone()));
        run(stale);
        assert!(rx.try_recv().is_err(), "no result was sent");
        // A drawing in progress stops at merman's next checkpoint.
        assert!(render_with(&request.code, &control).is_err());
    }
}
