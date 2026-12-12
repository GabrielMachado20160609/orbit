//! Arquivo comprimido do scrollback antigo de sessões ociosas.
//!
//! Uma linha da grade do `alacritty_terminal` custa uma célula de 24 bytes por
//! coluna, mesmo quando está vazia. Numa sessão parada há muito tempo, as
//! linhas mais antigas do histórico viram texto puro comprimido com deflate,
//! o que costuma ocupar menos de 1% da memória original.

use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::inflate::decompress_to_vec_with_limit;

/// Nível de compressão do deflate (rápido, com boa taxa para texto).
const LEVEL: u8 = 6;
/// Teto ao descomprimir um pedaço, contra dados corrompidos.
const MAX_CHUNK_BYTES: usize = 64 * 1024 * 1024;

/// Pedaços comprimidos, do mais antigo para o mais novo.
#[derive(Debug, Default, Clone)]
pub struct ScrollbackArchive {
    chunks: Vec<Vec<u8>>,
    lines: usize,
    raw_bytes: usize,
}

impl ScrollbackArchive {
    pub fn is_empty(&self) -> bool {
        self.lines == 0
    }

    /// Linhas guardadas no arquivo.
    pub fn lines(&self) -> usize {
        self.lines
    }

    /// Bytes ocupados pelos pedaços comprimidos.
    pub fn compressed_bytes(&self) -> usize {
        self.chunks.iter().map(Vec::len).sum()
    }

    /// Tamanho do texto antes da compressão.
    pub fn raw_bytes(&self) -> usize {
        self.raw_bytes
    }

    /// Acrescenta `lines` linhas de texto (já sem escapes), mais novas que as anteriores.
    pub fn push(&mut self, text: &str, lines: usize) {
        if lines == 0 {
            return;
        }
        let mut body = text.trim_end_matches('\n').to_string();
        body.push('\n');
        self.raw_bytes += body.len();
        self.lines += lines;
        self.chunks.push(compress_to_vec(body.as_bytes(), LEVEL));
    }

    /// Texto completo do arquivo, uma linha da grade por linha.
    pub fn text(&self) -> String {
        let mut out = String::with_capacity(self.raw_bytes);
        for chunk in &self.chunks {
            if let Ok(bytes) = decompress_to_vec_with_limit(chunk, MAX_CHUNK_BYTES) {
                out.push_str(&String::from_utf8_lossy(&bytes));
            }
        }
        out
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Resultado de uma compactação.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactReport {
    /// Linhas movidas da grade para o arquivo.
    pub lines: usize,
    /// Memória estimada liberada na grade.
    pub freed_bytes: usize,
    /// Bytes comprimidos acrescentados ao arquivo.
    pub archived_bytes: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_chunks_in_order_and_compresses_text() {
        let mut a = ScrollbackArchive::default();
        assert!(a.is_empty());
        let first: String = (0..500).map(|i| format!("linha {i} do build\n")).collect();
        a.push(&first, 500);
        a.push("mais uma\n\n", 1);
        assert_eq!(a.lines(), 501);
        let text = a.text();
        assert!(text.starts_with("linha 0 do build\n"));
        assert!(text.ends_with("linha 499 do build\nmais uma\n"));
        assert!(a.compressed_bytes() * 5 < a.raw_bytes());
        a.clear();
        assert!(a.is_empty());
        assert_eq!(a.text(), "");
    }
}
