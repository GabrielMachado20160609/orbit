//! Imagens inline pelo protocolo Kitty graphics (`ESC _ G <controle> ; <dados> ESC \`).
//!
//! O `alacritty_terminal` ignora sequencias APC, entao este modulo separa os comandos de
//! imagem dos bytes do PTY antes de alimentar o emulador, decodifica as imagens (PNG, RGB ou
//! RGBA, com zlib opcional) e guarda os posicionamentos em linhas absolutas do grid. O desenho
//! fica no widget do terminal.
//!
//! Fora do escopo por enquanto: transmissao por arquivo/memoria compartilhada, placeholders
//! Unicode (`U=1`), animacao e recortes da imagem de origem (`x,y,w,h`).

use std::collections::HashMap;
use std::io::Read;

use base64::Engine;
use iced::widget::image::Handle;

/// Maior comando APC aceito (controle + dados em base64 de um pedaco).
const MAX_APC_BYTES: usize = 8 * 1024 * 1024;
/// Maior soma de pedacos (`m=1`) de uma transmissao, ainda em base64.
const MAX_TRANSMISSION_BYTES: usize = 96 * 1024 * 1024;
/// Maior lado aceito, em pixels.
const MAX_SIDE: u32 = 10_000;
/// Maior imagem decodificada (RGBA).
const MAX_RGBA_BYTES: usize = 64 * 1024 * 1024;
/// Memoria total das imagens guardadas; acima disso as mais antigas saem.
const MAX_STORED_BYTES: usize = 192 * 1024 * 1024;

/// Pedaco da saida do PTY depois do filtro: bytes comuns ou o corpo de um comando de imagem
/// (sem o `G` inicial).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    Bytes(Vec<u8>),
    Graphics(Vec<u8>),
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum FilterState {
    #[default]
    Ground,
    /// Viu `ESC` fora de um APC.
    Esc,
    /// Dentro de `ESC _`.
    Apc,
    /// Viu `ESC` dentro de um APC (espera `\`).
    ApcEsc,
}

/// Separa sequencias APC dos bytes do PTY, inclusive quando chegam partidas entre leituras.
#[derive(Debug, Default)]
pub struct ApcFilter {
    state: FilterState,
    apc: Vec<u8>,
    overflow: bool,
}

impl ApcFilter {
    /// Caminho rapido: nada pendente e nenhum `ESC _` no pedaco.
    pub fn is_plain(&self, bytes: &[u8]) -> bool {
        self.state == FilterState::Ground
            && bytes.last() != Some(&0x1b)
            && !bytes.windows(2).any(|w| w == b"\x1b_")
    }

    pub fn split(&mut self, bytes: &[u8]) -> Vec<Piece> {
        let mut pieces = Vec::new();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            let byte = bytes[i];
            match self.state {
                FilterState::Ground => {
                    // Copia de uma vez ate o proximo ESC.
                    match bytes[i..].iter().position(|&b| b == 0x1b) {
                        Some(offset) => {
                            out.extend_from_slice(&bytes[i..i + offset]);
                            self.state = FilterState::Esc;
                            i += offset + 1;
                        }
                        None => {
                            out.extend_from_slice(&bytes[i..]);
                            i = bytes.len();
                        }
                    }
                    continue;
                }
                FilterState::Esc => {
                    if byte == b'_' {
                        self.state = FilterState::Apc;
                        self.apc.clear();
                        self.overflow = false;
                    } else if byte == 0x1b {
                        out.push(0x1b);
                    } else {
                        out.push(0x1b);
                        out.push(byte);
                        self.state = FilterState::Ground;
                    }
                }
                FilterState::Apc => {
                    if byte == 0x1b {
                        self.state = FilterState::ApcEsc;
                    } else {
                        // Copia ate o proximo ESC, respeitando o limite.
                        let end = bytes[i..]
                            .iter()
                            .position(|&b| b == 0x1b)
                            .map_or(bytes.len(), |p| i + p);
                        let chunk = &bytes[i..end];
                        if self.apc.len() + chunk.len() > MAX_APC_BYTES {
                            self.overflow = true;
                        } else if !self.overflow {
                            self.apc.extend_from_slice(chunk);
                        }
                        i = end;
                        continue;
                    }
                }
                FilterState::ApcEsc => {
                    if byte == b'\\' {
                        self.state = FilterState::Ground;
                        let body = std::mem::take(&mut self.apc);
                        if !self.overflow {
                            if let Some(rest) = body.strip_prefix(b"G") {
                                if !out.is_empty() {
                                    pieces.push(Piece::Bytes(std::mem::take(&mut out)));
                                }
                                pieces.push(Piece::Graphics(rest.to_vec()));
                            }
                        }
                        // Outros APC sao descartados (o emulador tambem os ignoraria).
                    } else {
                        // ESC sem `\`: o APC foi cancelado; reprocessa como escape comum.
                        self.apc.clear();
                        self.state = FilterState::Esc;
                        continue;
                    }
                }
            }
            i += 1;
        }
        if !out.is_empty() {
            pieces.push(Piece::Bytes(out));
        }
        pieces
    }
}

/// Chaves de controle de um comando de imagem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphicsCommand {
    pub action: u8,
    pub format: u32,
    pub transmission: u8,
    pub compression: Option<u8>,
    pub width: u32,
    pub height: u32,
    pub id: Option<u32>,
    pub placement_id: u32,
    pub more: bool,
    pub quiet: u8,
    pub cols: u32,
    pub rows: u32,
    pub no_move: bool,
    pub delete: u8,
    pub unicode_placeholder: bool,
    pub payload: Vec<u8>,
}

impl Default for GraphicsCommand {
    fn default() -> Self {
        Self {
            action: b't',
            format: 32,
            transmission: b'd',
            compression: None,
            width: 0,
            height: 0,
            id: None,
            placement_id: 0,
            more: false,
            quiet: 0,
            cols: 0,
            rows: 0,
            no_move: false,
            delete: b'a',
            unicode_placeholder: false,
            payload: Vec::new(),
        }
    }
}

impl GraphicsCommand {
    pub fn parse(body: &[u8]) -> Self {
        let (control, payload) = match body.iter().position(|&b| b == b';') {
            Some(pos) => (&body[..pos], &body[pos + 1..]),
            None => (body, &body[body.len()..]),
        };
        let mut cmd = Self {
            payload: payload.to_vec(),
            ..Self::default()
        };
        for pair in control.split(|&b| b == b',') {
            let Some(eq) = pair.iter().position(|&b| b == b'=') else {
                continue;
            };
            let (key, value) = (&pair[..eq], &pair[eq + 1..]);
            if key.len() != 1 || value.is_empty() {
                continue;
            }
            let number = || {
                std::str::from_utf8(value)
                    .ok()
                    .and_then(|v| v.parse::<u32>().ok())
            };
            let letter = value[0];
            match key[0] {
                b'a' => cmd.action = letter,
                b'f' => cmd.format = number().unwrap_or(cmd.format),
                b't' => cmd.transmission = letter,
                b'o' => cmd.compression = Some(letter),
                b's' => cmd.width = number().unwrap_or(0),
                b'v' => cmd.height = number().unwrap_or(0),
                b'i' => cmd.id = number().filter(|id| *id > 0),
                b'p' => cmd.placement_id = number().unwrap_or(0),
                b'm' => cmd.more = number() == Some(1),
                b'q' => cmd.quiet = number().unwrap_or(0).min(2) as u8,
                b'c' => cmd.cols = number().unwrap_or(0),
                b'r' => cmd.rows = number().unwrap_or(0),
                b'C' => cmd.no_move = number() == Some(1),
                b'd' => cmd.delete = letter,
                b'U' => cmd.unicode_placeholder = number() == Some(1),
                _ => {}
            }
        }
        cmd
    }
}

/// Imagem decodificada, pronta para o canvas.
#[derive(Debug, Clone)]
pub struct StoredImage {
    pub handle: Handle,
    pub width: u32,
    pub height: u32,
    bytes: usize,
    order: u64,
}

/// Onde uma imagem aparece no grid, em linhas absolutas (`history_size + linha`).
#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    pub image_id: u32,
    pub placement_id: u32,
    pub abs_line: i64,
    pub col: usize,
    pub cols: u32,
    pub rows: u32,
    /// Tamanho desenhado, em pixels logicos.
    pub width: f32,
    pub height: f32,
    pub alt_screen: bool,
}

/// Pedido de posicionamento que a sessao resolve com a posicao do cursor.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaceRequest {
    pub image_id: u32,
    pub placement_id: u32,
    pub cols: u32,
    pub rows: u32,
    pub width: f32,
    pub height: f32,
    pub move_cursor: bool,
}

#[derive(Debug, Default, PartialEq)]
pub struct CommandOutcome {
    pub reply: Option<Vec<u8>>,
    pub place: Option<PlaceRequest>,
    /// Pedido de apagar posicionamentos (as imagens com `d` maiusculo tambem saem).
    pub delete: Option<DeleteRequest>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteRequest {
    All {
        free: bool,
    },
    Image {
        id: u32,
        placement_id: u32,
        free: bool,
    },
    AtCursor {
        free: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum GraphicsError {
    NotSupported(&'static str),
    Invalid(&'static str),
    NotFound,
    BadData(&'static str),
    TooBig,
}

impl GraphicsError {
    fn message(&self) -> String {
        match self {
            Self::NotSupported(what) => format!("ENOTSUPPORTED:{what}"),
            Self::Invalid(what) => format!("EINVAL:{what}"),
            Self::NotFound => "ENOENT:image not found".to_string(),
            Self::BadData(what) => format!("EBADPNG:{what}"),
            Self::TooBig => "EFBIG:image too large".to_string(),
        }
    }
}

/// Estado das imagens de uma sessao.
#[derive(Debug, Default)]
pub struct KittyGraphics {
    pending: Option<GraphicsCommand>,
    images: HashMap<u32, StoredImage>,
    placements: Vec<Placement>,
    stored_bytes: usize,
    counter: u64,
    next_auto_id: u32,
}

impl KittyGraphics {
    pub fn placements(&self) -> &[Placement] {
        &self.placements
    }

    pub fn image(&self, id: u32) -> Option<&StoredImage> {
        self.images.get(&id)
    }

    pub fn is_empty(&self) -> bool {
        self.placements.is_empty() && self.pending.is_none()
    }

    /// Trata um comando (corpo sem o `G`). `cell` e o tamanho da celula em pixels logicos.
    pub fn handle(&mut self, body: &[u8], cell: (f32, f32)) -> CommandOutcome {
        let chunk = GraphicsCommand::parse(body);
        // Pedacos seguintes de uma transmissao trazem so `m` e os dados.
        let cmd = if let Some(mut pending) = self.pending.take() {
            if pending.payload.len() + chunk.payload.len() > MAX_TRANSMISSION_BYTES {
                return self.reply_for(&pending, Err(GraphicsError::TooBig));
            }
            pending.payload.extend_from_slice(&chunk.payload);
            if chunk.more {
                self.pending = Some(pending);
                return CommandOutcome::default();
            }
            pending.more = false;
            pending
        } else if chunk.more {
            self.pending = Some(chunk);
            return CommandOutcome::default();
        } else {
            chunk
        };

        match cmd.action {
            b't' | b'T' | b'q' => self.transmit(cmd, cell),
            b'p' => {
                let result = match cmd.id.and_then(|id| Some((id, self.images.get(&id)?))) {
                    Some((id, image)) => Ok(place_request(&cmd, id, image, cell)),
                    None => Err(GraphicsError::NotFound),
                };
                self.finish(&cmd, result)
            }
            b'd' => {
                let free = cmd.delete.is_ascii_uppercase();
                let delete = match cmd.delete.to_ascii_lowercase() {
                    b'a' => Some(DeleteRequest::All { free }),
                    b'i' => cmd.id.map(|id| DeleteRequest::Image {
                        id,
                        placement_id: cmd.placement_id,
                        free,
                    }),
                    b'c' => Some(DeleteRequest::AtCursor { free }),
                    _ => None,
                };
                CommandOutcome {
                    delete,
                    ..CommandOutcome::default()
                }
            }
            _ => self.reply_for(&cmd, Err(GraphicsError::NotSupported("acao"))),
        }
    }

    fn transmit(&mut self, cmd: GraphicsCommand, cell: (f32, f32)) -> CommandOutcome {
        if cmd.transmission != b'd' {
            return self.reply_for(&cmd, Err(GraphicsError::NotSupported("so dados diretos")));
        }
        if cmd.unicode_placeholder {
            return self.reply_for(
                &cmd,
                Err(GraphicsError::NotSupported("placeholders unicode")),
            );
        }
        let decoded = decode_image(&cmd);
        if cmd.action == b'q' {
            return self.reply_for(&cmd, decoded.map(|_| ()));
        }
        let (rgba, width, height) = match decoded {
            Ok(image) => image,
            Err(err) => return self.reply_for(&cmd, Err(err)),
        };
        let id = cmd.id.unwrap_or_else(|| self.auto_id());
        self.store(id, rgba, width, height);
        if cmd.action == b'T' {
            let place = place_request(&cmd, id, &self.images[&id], cell);
            self.finish(&cmd, Ok(place))
        } else {
            self.reply_for(&cmd, Ok(()))
        }
    }

    fn finish(
        &self,
        cmd: &GraphicsCommand,
        result: Result<PlaceRequest, GraphicsError>,
    ) -> CommandOutcome {
        match result {
            Ok(place) => CommandOutcome {
                place: Some(place),
                ..self.reply_for(cmd, Ok(()))
            },
            Err(err) => self.reply_for(cmd, Err(err)),
        }
    }

    fn reply_for(
        &self,
        cmd: &GraphicsCommand,
        result: Result<(), GraphicsError>,
    ) -> CommandOutcome {
        CommandOutcome {
            reply: reply_bytes(cmd, &result),
            ..CommandOutcome::default()
        }
    }

    fn auto_id(&mut self) -> u32 {
        // Ids sem numero do programa ficam numa faixa alta para nao colidir.
        self.next_auto_id = self.next_auto_id.wrapping_add(1);
        u32::MAX - self.next_auto_id
    }

    fn store(&mut self, id: u32, rgba: Vec<u8>, width: u32, height: u32) {
        if let Some(old) = self.images.remove(&id) {
            self.stored_bytes -= old.bytes;
        }
        let bytes = rgba.len();
        self.counter += 1;
        self.images.insert(
            id,
            StoredImage {
                handle: Handle::from_rgba(width, height, rgba),
                width,
                height,
                bytes,
                order: self.counter,
            },
        );
        self.stored_bytes += bytes;
        self.evict(id);
    }

    /// Libera as imagens mais antigas (primeiro as que nao estao na tela) ate caber no limite.
    fn evict(&mut self, keep: u32) {
        while self.stored_bytes > MAX_STORED_BYTES {
            let placed = |id: &u32| self.placements.iter().any(|p| p.image_id == *id);
            let victim = self
                .images
                .iter()
                .filter(|(id, _)| **id != keep)
                .min_by_key(|(id, image)| (placed(id), image.order))
                .map(|(id, _)| *id);
            let Some(victim) = victim else { break };
            self.free_image(victim);
        }
    }

    fn free_image(&mut self, id: u32) {
        if let Some(image) = self.images.remove(&id) {
            self.stored_bytes -= image.bytes;
        }
        self.placements.retain(|p| p.image_id != id);
    }

    /// Registra um posicionamento resolvido. O mesmo par (imagem, posicionamento) com numero
    /// substitui o anterior.
    pub fn add_placement(&mut self, placement: Placement) {
        if placement.placement_id != 0 {
            self.placements.retain(|p| {
                p.image_id != placement.image_id || p.placement_id != placement.placement_id
            });
        }
        self.placements.push(placement);
    }

    /// Aplica um pedido de apagar. `cursor` e (linha absoluta, coluna) do cursor.
    pub fn apply_delete(&mut self, request: DeleteRequest, cursor: (i64, usize), alt: bool) {
        let mut touched = Vec::new();
        let free = match request {
            DeleteRequest::All { free } => {
                self.placements.retain(|p| {
                    let hit = p.alt_screen == alt;
                    if hit {
                        touched.push(p.image_id);
                    }
                    !hit
                });
                free
            }
            DeleteRequest::Image {
                id,
                placement_id,
                free,
            } => {
                self.placements.retain(|p| {
                    let hit =
                        p.image_id == id && (placement_id == 0 || p.placement_id == placement_id);
                    !hit
                });
                touched.push(id);
                free
            }
            DeleteRequest::AtCursor { free } => {
                let (line, col) = cursor;
                self.placements.retain(|p| {
                    let hit = p.alt_screen == alt
                        && line >= p.abs_line
                        && line < p.abs_line + i64::from(p.rows.max(1))
                        && col >= p.col
                        && col < p.col + p.cols.max(1) as usize;
                    if hit {
                        touched.push(p.image_id);
                    }
                    !hit
                });
                free
            }
        };
        if free {
            for id in touched {
                if !self.placements.iter().any(|p| p.image_id == id) {
                    self.free_image(id);
                }
            }
        }
    }

    /// Sobe os posicionamentos do grid principal `lines` linhas (historico cheio rolou) e tira
    /// os que sairam do historico.
    pub fn shift_placements(&mut self, lines: i64) {
        for p in self.placements.iter_mut().filter(|p| !p.alt_screen) {
            p.abs_line -= lines;
        }
        self.placements
            .retain(|p| p.alt_screen || p.abs_line + i64::from(p.rows) > 0);
    }

    /// Onde está cada imagem da tela principal, para acompanhar o texto num redimensionamento.
    pub fn main_screen_anchors(&self) -> Vec<(i64, usize)> {
        self.placements
            .iter()
            .filter(|p| !p.alt_screen)
            .map(|p| (p.abs_line, 0))
            .collect()
    }

    /// Novas linhas das imagens de [`Self::main_screen_anchors`], na mesma ordem; as que ficaram
    /// sem linha saíram do histórico.
    pub fn move_main_screen(&mut self, lines: &[Option<(i64, usize)>]) {
        let mut lines = lines.iter();
        self.placements.retain_mut(|p| {
            if p.alt_screen {
                return true;
            }
            match lines.next().copied().flatten() {
                Some((line, _)) => {
                    p.abs_line = line;
                    true
                }
                None => false,
            }
        });
    }

    /// Remove posicionamentos que cumprem o criterio. Devolve se algum saiu.
    pub fn retain_placements(&mut self, keep: impl Fn(&Placement) -> bool) -> bool {
        let before = self.placements.len();
        self.placements.retain(|p| keep(p));
        before != self.placements.len()
    }
}

fn place_request(
    cmd: &GraphicsCommand,
    image_id: u32,
    image: &StoredImage,
    cell: (f32, f32),
) -> PlaceRequest {
    let (cell_w, cell_h) = (cell.0.max(1.0), cell.1.max(1.0));
    let (w, h) = (image.width as f32, image.height as f32);
    let (cols, rows, width, height) = match (cmd.cols, cmd.rows) {
        (0, 0) => (
            (w / cell_w).ceil().max(1.0) as u32,
            (h / cell_h).ceil().max(1.0) as u32,
            w,
            h,
        ),
        (c, 0) => {
            let width = c as f32 * cell_w;
            let height = width * h / w.max(1.0);
            (c, (height / cell_h).ceil().max(1.0) as u32, width, height)
        }
        (0, r) => {
            let height = r as f32 * cell_h;
            let width = height * w / h.max(1.0);
            ((width / cell_w).ceil().max(1.0) as u32, r, width, height)
        }
        (c, r) => (c, r, c as f32 * cell_w, r as f32 * cell_h),
    };
    PlaceRequest {
        image_id,
        placement_id: cmd.placement_id,
        cols,
        rows,
        width,
        height,
        move_cursor: !cmd.no_move,
    }
}

/// Resposta para o programa, so quando ele deu um id e nao pediu silencio.
fn reply_bytes(cmd: &GraphicsCommand, result: &Result<(), GraphicsError>) -> Option<Vec<u8>> {
    let id = cmd.id?;
    let message = match result {
        Ok(()) if cmd.quiet >= 1 => return None,
        Ok(()) => "OK".to_string(),
        Err(_) if cmd.quiet >= 2 => return None,
        Err(err) => err.message(),
    };
    let mut keys = format!("i={id}");
    if cmd.placement_id != 0 {
        keys.push_str(&format!(",p={}", cmd.placement_id));
    }
    Some(format!("\x1b_G{keys};{message}\x1b\\").into_bytes())
}

/// Decodifica os dados de uma transmissao direta em RGBA.
fn decode_image(cmd: &GraphicsCommand) -> Result<(Vec<u8>, u32, u32), GraphicsError> {
    let payload: Vec<u8> = cmd
        .payload
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if payload.is_empty() {
        return Err(GraphicsError::Invalid("sem dados"));
    }
    let raw = base64::engine::general_purpose::STANDARD
        .decode(&payload)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&payload))
        .map_err(|_| GraphicsError::Invalid("base64"))?;
    let data = match cmd.compression {
        None => raw,
        Some(b'z') => {
            let mut out = Vec::new();
            flate2::read::ZlibDecoder::new(raw.as_slice())
                .take(MAX_RGBA_BYTES as u64 + 1)
                .read_to_end(&mut out)
                .map_err(|_| GraphicsError::Invalid("zlib"))?;
            if out.len() > MAX_RGBA_BYTES {
                return Err(GraphicsError::TooBig);
            }
            out
        }
        Some(_) => return Err(GraphicsError::NotSupported("compressao")),
    };

    match cmd.format {
        100 => {
            let reader = image::io::Reader::with_format(
                std::io::Cursor::new(&data),
                image::ImageFormat::Png,
            );
            let (w, h) = reader
                .into_dimensions()
                .map_err(|_| GraphicsError::BadData("png invalido"))?;
            check_size(w, h)?;
            let decoded = image::load_from_memory_with_format(&data, image::ImageFormat::Png)
                .map_err(|_| GraphicsError::BadData("png invalido"))?
                .into_rgba8();
            let (w, h) = decoded.dimensions();
            Ok((decoded.into_raw(), w, h))
        }
        24 | 32 => {
            let (w, h) = (cmd.width, cmd.height);
            if w == 0 || h == 0 {
                return Err(GraphicsError::Invalid("largura e altura"));
            }
            check_size(w, h)?;
            let channels = if cmd.format == 32 { 4 } else { 3 };
            let expected = w as usize * h as usize * channels;
            if data.len() < expected {
                return Err(GraphicsError::Invalid("dados insuficientes"));
            }
            let rgba = if channels == 4 {
                data[..expected].to_vec()
            } else {
                let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
                for px in data[..expected].as_chunks::<3>().0 {
                    rgba.extend_from_slice(px);
                    rgba.push(255);
                }
                rgba
            };
            Ok((rgba, w, h))
        }
        _ => Err(GraphicsError::NotSupported("formato")),
    }
}

fn check_size(w: u32, h: u32) -> Result<(), GraphicsError> {
    if w == 0 || h == 0 {
        return Err(GraphicsError::Invalid("tamanho"));
    }
    if w > MAX_SIDE || h > MAX_SIDE || w as usize * h as usize * 4 > MAX_RGBA_BYTES {
        return Err(GraphicsError::TooBig);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn png_2x1() -> Vec<u8> {
        let img = image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut out),
                image::ImageOutputFormat::Png,
            )
            .unwrap();
        out
    }

    #[test]
    fn filter_extracts_graphics_and_keeps_text() {
        let mut filter = ApcFilter::default();
        let pieces = filter.split(b"ab\x1b_Ga=T;QUJD\x1b\\cd\x1b[0m");
        assert_eq!(
            pieces,
            vec![
                Piece::Bytes(b"ab".to_vec()),
                Piece::Graphics(b"a=T;QUJD".to_vec()),
                Piece::Bytes(b"cd\x1b[0m".to_vec()),
            ]
        );
    }

    #[test]
    fn filter_handles_sequences_split_across_reads() {
        let input = b"x\x1b_Gi=7,a=q;AAAA\x1b\\y";
        for cut in 1..input.len() {
            let mut filter = ApcFilter::default();
            let mut pieces = filter.split(&input[..cut]);
            pieces.extend(filter.split(&input[cut..]));
            let text: Vec<u8> = pieces
                .iter()
                .filter_map(|p| match p {
                    Piece::Bytes(b) => Some(b.clone()),
                    Piece::Graphics(_) => None,
                })
                .flatten()
                .collect();
            let graphics: Vec<_> = pieces
                .iter()
                .filter(|p| matches!(p, Piece::Graphics(_)))
                .collect();
            assert_eq!(text, b"xy", "corte em {cut}");
            assert_eq!(graphics.len(), 1, "corte em {cut}");
        }
    }

    #[test]
    fn filter_drops_other_apc_and_keeps_other_escapes() {
        let mut filter = ApcFilter::default();
        let pieces = filter.split(b"\x1b_Xfoo\x1b\\\x1b]0;t\x07\x1b\x1b[1m");
        assert_eq!(
            pieces,
            vec![Piece::Bytes(b"\x1b]0;t\x07\x1b\x1b[1m".to_vec())]
        );
        assert!(filter.is_plain(b"plain \x1b[1m"));
        assert!(!filter.is_plain(b"a\x1b_G"));
    }

    #[test]
    fn parse_reads_control_keys() {
        let cmd = GraphicsCommand::parse(b"a=T,f=100,i=42,p=3,c=10,r=2,C=1,q=1,m=1;ZGF0YQ==");
        assert_eq!(cmd.action, b'T');
        assert_eq!(cmd.format, 100);
        assert_eq!(cmd.id, Some(42));
        assert_eq!(cmd.placement_id, 3);
        assert_eq!((cmd.cols, cmd.rows), (10, 2));
        assert!(cmd.no_move && cmd.more);
        assert_eq!(cmd.quiet, 1);
        assert_eq!(cmd.payload, b"ZGF0YQ==");
    }

    #[test]
    fn transmit_and_place_png_replies_ok() {
        let mut state = KittyGraphics::default();
        let body = format!("a=T,f=100,i=5;{}", b64(&png_2x1()));
        let outcome = state.handle(body.as_bytes(), (8.0, 16.0));
        assert_eq!(outcome.reply.as_deref(), Some(&b"\x1b_Gi=5;OK\x1b\\"[..]));
        let place = outcome.place.expect("posiciona");
        assert_eq!((place.cols, place.rows), (1, 1));
        assert_eq!((place.width, place.height), (2.0, 1.0));
        assert!(place.move_cursor);
        assert_eq!(state.image(5).map(|i| (i.width, i.height)), Some((2, 1)));
    }

    #[test]
    fn chunked_rgb_transmission_is_joined() {
        let mut state = KittyGraphics::default();
        let pixels = vec![10u8; 4 * 2 * 3];
        let encoded = b64(&pixels);
        let (first, second) = encoded.split_at(16);
        let a = state.handle(
            format!("a=T,f=24,s=4,v=2,c=4,i=9,m=1;{first}").as_bytes(),
            (8.0, 16.0),
        );
        assert_eq!(a, CommandOutcome::default());
        let b = state.handle(format!("m=0;{second}").as_bytes(), (8.0, 16.0));
        let place = b.place.expect("posiciona no ultimo pedaco");
        assert_eq!((place.cols, place.rows), (4, 1));
        assert_eq!(place.width, 32.0);
        assert_eq!(state.image(9).map(|i| i.width), Some(4));
    }

    #[test]
    fn errors_and_quiet_modes() {
        let mut state = KittyGraphics::default();
        let missing = state.handle(b"a=p,i=77", (8.0, 16.0));
        assert!(missing
            .reply
            .as_deref()
            .is_some_and(|r| r.starts_with(b"\x1b_Gi=77;ENOENT")));
        let file = state.handle(b"a=t,t=f,i=3;L3RtcC94", (8.0, 16.0));
        assert!(file
            .reply
            .as_deref()
            .is_some_and(|r| r.starts_with(b"\x1b_Gi=3;ENOTSUPPORTED")));
        assert_eq!(
            state.handle(b"a=t,t=f,i=3,q=2;eA==", (8.0, 16.0)).reply,
            None
        );
        // Sem id nao ha resposta, nem de erro.
        assert_eq!(state.handle(b"a=p", (8.0, 16.0)).reply, None);
        // Consulta valida responde OK sem guardar.
        let query = format!("a=q,i=31,s=1,v=1,f=32;{}", b64(&[1, 2, 3, 4]));
        assert_eq!(
            state.handle(query.as_bytes(), (8.0, 16.0)).reply.as_deref(),
            Some(&b"\x1b_Gi=31;OK\x1b\\"[..])
        );
        assert!(state.image(31).is_none());
    }

    #[test]
    fn delete_by_id_frees_image_with_uppercase() {
        let mut state = KittyGraphics::default();
        let body = format!("a=t,f=32,s=1,v=1,i=2;{}", b64(&[0, 0, 0, 255]));
        state.handle(body.as_bytes(), (8.0, 16.0));
        state.add_placement(Placement {
            image_id: 2,
            placement_id: 0,
            abs_line: 4,
            col: 0,
            cols: 1,
            rows: 1,
            width: 1.0,
            height: 1.0,
            alt_screen: false,
        });
        let outcome = state.handle(b"a=d,d=i,i=2", (8.0, 16.0));
        assert_eq!(
            outcome.delete,
            Some(DeleteRequest::Image {
                id: 2,
                placement_id: 0,
                free: false
            })
        );
        state.apply_delete(outcome.delete.unwrap(), (0, 0), false);
        assert!(state.placements().is_empty());
        assert!(state.image(2).is_some());
        state.apply_delete(
            DeleteRequest::Image {
                id: 2,
                placement_id: 0,
                free: true,
            },
            (0, 0),
            false,
        );
        assert!(state.image(2).is_none());
    }
}
