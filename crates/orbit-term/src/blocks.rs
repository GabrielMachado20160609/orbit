use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use orbit_core::{BlockId, CommandBlock};
use orbit_pty::{Osc133Event, Osc133Parser, ProgressState};

use alacritty_terminal::grid::Dimensions;

use crate::emulator::{TermEvent, TerminalEmulator};
use crate::reflow::GridPos;

mod realign;

const MAX_TRACKED_BLOCKS: usize = 500;

/// Result of feeding raw PTY bytes through [`BlockTracker`] and [`TerminalEmulator`] together.
#[derive(Debug, Default)]
pub struct BlockFeedResult {
    pub term_events: Vec<TermEvent>,
    pub cwd_changed: Option<String>,
    pub blocks_changed: bool,
    pub block_finished: bool,
}

/// Synchronizes OSC 133 / 633 / 7 semantic markers with `alacritty_terminal` absolute grid lines
/// to build Warp-style command blocks with live and scrollback output extraction.
pub struct BlockTracker {
    blocks: Vec<CommandBlock>,
    active_block_idx: Option<usize>,
    selected_block_idx: Option<usize>,
    pending_prompt_start_line: Option<i64>,
    pending_command_start: Option<(i64, usize)>,
    pending_command_text: Option<String>,
    current_cwd: Option<String>,
    osc_parser: Osc133Parser,
    /// Last scrollback size seen; a drop means the grid was cleared (`ESC[3J`, reset).
    last_history: Option<usize>,
    /// Trailing bytes of the previous PTY read, to spot `ESC[3J` split across reads.
    seq_tail: Vec<u8>,
    /// Current `OSC 9;4` progress report; cleared by state 0, on command finish and new prompt.
    progress: Option<CommandProgress>,
    /// Column where the output of a finished block stopped without a line break.
    open_ends: HashMap<BlockId, usize>,
    /// Blocks whose last line was drawn over by the prompt after a resize.
    overwritten: HashSet<BlockId>,
    realign: realign::Realign,
}

/// Progress reported by the running command through `OSC 9 ; 4`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandProgress {
    /// Never [`ProgressState::Hidden`]: that clears the progress instead.
    pub state: ProgressState,
    /// 0..=100; `None` for indeterminate or when the program sent no value.
    pub percent: Option<u8>,
}

impl Default for BlockTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl BlockTracker {
    pub fn new() -> Self {
        Self {
            blocks: Vec::new(),
            active_block_idx: None,
            selected_block_idx: None,
            pending_prompt_start_line: None,
            pending_command_start: None,
            pending_command_text: None,
            current_cwd: None,
            osc_parser: Osc133Parser::new(),
            last_history: None,
            seq_tail: Vec::new(),
            progress: None,
            open_ends: HashMap::new(),
            overwritten: HashSet::new(),
            realign: realign::Realign::default(),
        }
    }

    /// Current command progress (`OSC 9;4`), if any. Does not touch block anchors.
    pub fn progress(&self) -> Option<CommandProgress> {
        self.progress
    }

    pub fn blocks(&self) -> &[CommandBlock] {
        &self.blocks
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.selected_block_idx
            .filter(|&idx| idx < self.blocks.len())
    }

    pub fn selected_block(&self) -> Option<&CommandBlock> {
        self.selected_index().and_then(|idx| self.blocks.get(idx))
    }

    /// Column where the output of a finished block stopped, when it did not end with a line break:
    /// the next prompt starts right there, in the last line of the output.
    pub fn open_end(&self, id: BlockId) -> Option<usize> {
        let col = *self.open_ends.get(&id)?;
        let at = self.blocks.iter().position(|b| b.id == id)?;
        let end = self.blocks[at].output_end_line?;
        // zsh moves to a new line by itself before the prompt.
        let next = match self.blocks.get(at + 1) {
            Some(next) => next.prompt_start_line,
            None => self.pending_prompt_start_line,
        };
        next.is_none_or(|prompt| prompt < end).then_some(col)
    }

    pub fn block_by_id(&self, id: BlockId) -> Option<&CommandBlock> {
        self.blocks.iter().find(|b| b.id == id)
    }

    pub fn current_cwd(&self) -> Option<&str> {
        self.current_cwd.as_deref()
    }

    /// Start of the command input being typed (`OSC 133;B`: absolute line and
    /// column), while the prompt is still active. `None` once the command is
    /// submitted (`OSC 133;C` consumes the marker and opens a running block),
    /// before the next prompt's `B`, or when the grid was cleared.
    pub fn prompt_input_start(&self) -> Option<(i64, usize)> {
        if self.active_block_idx.is_some() {
            return None;
        }
        self.pending_command_start
    }

    /// Feed raw PTY bytes in exact lockstep with `emulator` so each OSC 133/633/7 marker
    /// captures the exact cursor line at the byte where the marker terminates.
    pub fn feed(&mut self, emulator: &mut TerminalEmulator, bytes: &[u8]) -> BlockFeedResult {
        self.feed_at(emulator, bytes, Utc::now())
    }

    /// Deterministic-clock variant of [`Self::feed`] for testing block durations.
    pub fn feed_at(
        &mut self,
        emulator: &mut TerminalEmulator,
        bytes: &[u8],
        now: DateTime<Utc>,
    ) -> BlockFeedResult {
        if bytes.is_empty() {
            return BlockFeedResult::default();
        }

        let mut cleared = self.sync_history(emulator);
        let located = self.osc_parser.feed_markers_with_offsets(bytes);
        let clear_ends = self.scan_scrollback_clears(bytes);

        // Cut points in byte order: each marker (applied after the byte that terminates it) and
        // each `ESC[3J` (blocks are detached right after it, before any later marker).
        let mut cuts: Vec<(usize, Option<Osc133Event>)> = located
            .into_iter()
            .map(|m| ((m.byte_offset + 1).min(bytes.len()), Some(m.event)))
            .chain(clear_ends.into_iter().map(|end| (end, None)))
            .collect();
        cuts.sort_by_key(|(end, _)| *end);

        let mut result = BlockFeedResult::default();
        let mut consumed = 0usize;

        for (end, event) in cuts {
            if end > consumed {
                emulator.feed(&bytes[consumed..end]);
                cleared |= self.sync_history(emulator);
                result.term_events.extend(emulator.drain_events());
                consumed = end;
            }

            let Some(event) = event else {
                // `ESC[3J` inside a pager/editor targets the alt grid, not the main scrollback.
                if !emulator.is_alt_screen() {
                    cleared |= self.detach_blocks();
                }
                continue;
            };
            let (changed, finished, cwd) = self.apply_marker(emulator, event, now);
            if changed {
                result.blocks_changed = true;
            }
            if finished {
                result.block_finished = true;
            }
            if let Some(new_cwd) = cwd {
                result.cwd_changed = Some(new_cwd);
            }
        }

        if consumed < bytes.len() {
            emulator.feed(&bytes[consumed..]);
            cleared |= self.sync_history(emulator);
            result.term_events.extend(emulator.drain_events());
        }

        if cleared && !emulator.is_alt_screen() {
            // O histórico foi limpo (`clear`, reset): o que estava arquivado some junto.
            emulator.clear_archive();
        }
        result.blocks_changed |= cleared;
        result.blocks_changed |= self.realign(emulator, now);
        result
    }

    /// Compacta o histórico ocioso de `emulator` (veja
    /// [`TerminalEmulator::compact_history`]) e corrige as âncoras dos blocos:
    /// as linhas restantes sobem `lines` posições, e blocos que começavam nas
    /// linhas arquivadas ficam desligados da grade, com a saída já guardada.
    pub fn compact_history(
        &mut self,
        emulator: &mut TerminalEmulator,
        keep: usize,
        min_lines: usize,
    ) -> Option<crate::archive::CompactReport> {
        let history = emulator.history_size();
        let mut keep = keep;
        // Um comando ainda rodando mantém o começo dele na grade, para que a
        // saída completa continue extraível quando ele terminar.
        if let Some(start) = self
            .active_block_idx
            .and_then(|idx| self.blocks.get(idx))
            .filter(|b| b.finished_at.is_none())
            .and_then(|b| {
                b.prompt_start_line
                    .or(b.command_start_line)
                    .or(b.output_start_line)
            })
        {
            keep = keep.max(history.saturating_sub(start.max(0) as usize));
        }
        if history.saturating_sub(keep) < min_lines.max(1) {
            return None;
        }
        let report = emulator.compact_history(keep)?;
        let shift = report.lines as i64;
        let moved = |line: Option<i64>| line.map(|l| l - shift);
        for block in &mut self.blocks {
            let anchors = [
                block.prompt_start_line,
                block.command_start_line,
                block.output_start_line,
                block.output_end_line,
            ];
            if anchors.iter().flatten().any(|l| *l - shift < 0) {
                detach(block);
                continue;
            }
            block.prompt_start_line = moved(block.prompt_start_line);
            block.command_start_line = moved(block.command_start_line);
            block.output_start_line = moved(block.output_start_line);
            block.output_end_line = moved(block.output_end_line);
        }
        self.pending_prompt_start_line = self
            .pending_prompt_start_line
            .map(|l| l - shift)
            .filter(|l| *l >= 0);
        self.pending_command_start = self
            .pending_command_start
            .map(|(l, c)| (l - shift, c))
            .filter(|(l, _)| *l >= 0);
        self.last_history = Some(emulator.history_size());
        Some(report)
    }

    /// Redimensiona o emulador levando as âncoras dos blocos junto com o texto. `extra` são
    /// posições de quem mais guarda linhas (imagens); voltam no mesmo formato de
    /// [`TerminalEmulator::resize_keeping`]. `None` quando o tamanho não mudou.
    pub fn resize(
        &mut self,
        emulator: &mut TerminalEmulator,
        cols: u16,
        rows: u16,
        extra: &[GridPos],
    ) -> Option<Vec<Option<GridPos>>> {
        self.resize_at(emulator, cols, rows, extra, Utc::now())
    }

    fn resize_at(
        &mut self,
        emulator: &mut TerminalEmulator,
        cols: u16,
        rows: u16,
        extra: &[GridPos],
        now: DateTime<Utc>,
    ) -> Option<Vec<Option<GridPos>>> {
        let mut points = extra.to_vec();
        // Coluna do prompt que começa logo depois de uma saída sem quebra no fim; zero nos outros.
        let mut shared = None;
        let prompt_at = |shared: Option<GridPos>, line: i64| match shared {
            Some((l, col)) if l == line => (line, col),
            _ => (line, 0),
        };
        for block in &self.blocks {
            points.extend(block.prompt_start_line.map(|l| prompt_at(shared, l)));
            shared = block
                .output_end_line
                .zip(self.open_ends.get(&block.id))
                .map(|(l, col)| (l - 1, *col));
            points.extend(block.command_start_line.map(|l| (l, 0)));
            points.extend(block.output_start_line.map(|l| (l, block.output_start_col)));
            // Sem quebra no fim, o que se acompanha é o ponto exato onde a saída parou.
            points.extend(
                block
                    .output_end_line
                    .map(|l| match self.open_ends.get(&block.id) {
                        Some(col) => (l - 1, *col),
                        None => (l, 0),
                    }),
            );
        }
        points.extend(self.pending_prompt_start_line.map(|l| prompt_at(shared, l)));
        points.extend(self.pending_command_start);

        let placed = emulator.resize_keeping(cols, rows, &points)?;
        self.note_resize(now);
        let (extra, anchors) = placed.split_at(extra.len());
        let mut anchors = anchors.iter().copied();
        // Uma resposta por ponto pedido, na mesma ordem; `lost` quando o texto saiu da grade.
        let mut lost = false;
        let mut follow = |had: Option<i64>| -> Option<GridPos> {
            had?;
            let place = anchors.next().flatten();
            lost |= place.is_none();
            place
        };
        let last = self.blocks.last().map(|b| b.id);
        for block in &mut self.blocks {
            let prompt = follow(block.prompt_start_line);
            let command = follow(block.command_start_line);
            let output = follow(block.output_start_line);
            let end = follow(block.output_end_line);
            block.prompt_start_line = prompt.map(|(l, _)| l);
            block.command_start_line = command.map(|(l, _)| l);
            block.output_start_line = output.map(|(l, _)| l);
            block.output_start_col = output.map_or(0, |(_, c)| c);
            block.output_end_line = match (end, self.open_ends.get_mut(&block.id)) {
                // O shell redesenha o prompt no começo da linha, por cima do fim da saída.
                (Some((l, _)), Some(_)) if Some(block.id) == last => {
                    self.open_ends.remove(&block.id);
                    self.overwritten.insert(block.id);
                    Some(l)
                }
                (Some((l, 0)), Some(_)) => {
                    self.open_ends.remove(&block.id);
                    Some(l)
                }
                (Some((l, c)), Some(col)) => {
                    *col = c;
                    Some(l + 1)
                }
                (end, _) => end.map(|(l, _)| l),
            };
        }
        self.pending_prompt_start_line = follow(self.pending_prompt_start_line).map(|(l, _)| l);
        self.pending_command_start = follow(self.pending_command_start.map(|(l, _)| l));
        if lost {
            for block in &mut self.blocks {
                // Meio bloco na grade não serve: a saída dele já está guardada.
                if block.finished_at.is_some()
                    && (block.prompt_start_line.is_none() || block.output_start_line.is_none())
                {
                    detach(block);
                }
            }
        }
        // O histórico encolhe quando as linhas voltam a caber: isso não é um `clear`.
        self.last_history = Some(emulator.on_main_screen(|grid| grid.history_size()));
        Some(extra.to_vec())
    }

    /// End offsets (exclusive, in `bytes`) of every `ESC[3J` (erase saved lines), also when the
    /// sequence is split across PTY reads. `clear` emits it after `ESC[2J`; the net effect on
    /// the grid can leave `history_size` unchanged, so the size alone cannot detect it.
    fn scan_scrollback_clears(&mut self, bytes: &[u8]) -> Vec<usize> {
        const SEQ: &[u8] = b"\x1b[3J";
        let keep = SEQ.len() - 1;
        let mut buf = Vec::with_capacity(self.seq_tail.len() + bytes.len());
        buf.extend_from_slice(&self.seq_tail);
        buf.extend_from_slice(bytes);
        let carried = self.seq_tail.len();
        let ends = buf
            .windows(SEQ.len())
            .enumerate()
            .filter(|(_, w)| *w == SEQ)
            .map(|(i, _)| i + SEQ.len() - carried)
            .collect();
        self.seq_tail = buf[buf.len().saturating_sub(keep)..].to_vec();
        ends
    }

    /// Detect a scrollback drop (`clear` sends `ESC[3J`, which also empties the viewport) and
    /// detach every block from the grid: the old absolute anchors would point at blank or wrong
    /// lines. Detached blocks keep their snapshotted output and are skipped by the grid overlay
    /// (same path as restored blocks); blocks created afterwards get fresh, correct anchors.
    /// Returns true when blocks were detached.
    fn sync_history(&mut self, emulator: &TerminalEmulator) -> bool {
        // The alt grid (less, vim, htop) has no scrollback: its `history_size` is 0 and says
        // nothing about the main grid, so only compare while on the main screen. On exit the
        // main grid's history is back to its previous value, so no false drop is seen.
        if emulator.is_alt_screen() {
            return false;
        }
        let now = emulator.history_size();
        let prev = self.last_history.replace(now);
        if prev.is_none_or(|p| now >= p) {
            return false;
        }
        self.detach_blocks()
    }

    fn detach_blocks(&mut self) -> bool {
        self.pending_prompt_start_line = None;
        self.pending_command_start = None;
        let mut changed = false;
        for block in &mut self.blocks {
            changed |= block.prompt_start_line.is_some()
                || block.command_start_line.is_some()
                || block.output_start_line.is_some();
            detach(block);
        }
        changed
    }

    fn apply_marker(
        &mut self,
        emulator: &TerminalEmulator,
        event: Osc133Event,
        now: DateTime<Utc>,
    ) -> (bool, bool, Option<String>) {
        match event {
            Osc133Event::CwdChanged(cwd) => {
                self.current_cwd = Some(cwd.clone());
                (false, false, Some(cwd))
            }
            Osc133Event::Notify { .. } => (false, false, None),
            Osc133Event::Progress { state, percent } => {
                self.progress =
                    (state != ProgressState::Hidden).then_some(CommandProgress { state, percent });
                (false, false, None)
            }
            Osc133Event::PromptStart => {
                if emulator.is_alt_screen() {
                    return (false, false, None);
                }
                self.progress = None;
                let mut changed = false;
                let mut finished = false;
                if self.active_block_idx.is_some() {
                    self.finish_active_block(emulator, None, None, now);
                    changed = true;
                    finished = true;
                }
                self.pending_prompt_start_line = Some(emulator.cursor_abs_line());
                self.note_prompt_start(emulator);
                self.pending_command_start = None;
                self.pending_command_text = None;
                (changed, finished, None)
            }
            Osc133Event::CommandStart => {
                if emulator.is_alt_screen() {
                    return (false, false, None);
                }
                self.pending_command_start =
                    Some((emulator.cursor_abs_line(), emulator.cursor_column()));
                self.note_prompt(emulator);
                (false, false, None)
            }
            Osc133Event::CommandLine(cmd) => {
                if emulator.is_alt_screen() {
                    return (false, false, None);
                }
                let trimmed = cmd.trim();
                if !trimmed.is_empty() {
                    self.pending_command_text = Some(trimmed.to_string());
                }
                (false, false, None)
            }
            Osc133Event::CommandExecuted { command } => {
                if emulator.is_alt_screen() {
                    return (false, false, None);
                }
                let cur_line = emulator.cursor_abs_line();
                let cur_col = emulator.cursor_column();

                let resolved_cmd = command
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| self.pending_command_text.take())
                    .or_else(|| {
                        self.pending_command_start.map(|(sl, sc)| {
                            emulator.extract_inline_range(sl, sc, cur_line, cur_col)
                        })
                    })
                    .unwrap_or_default();

                let cleaned = resolved_cmd.trim().to_string();
                if cleaned.is_empty() {
                    return (false, false, None);
                }

                // A second "command started" mark at the very spot where the running block's
                // output begins, with nothing printed in between, is the same command marked
                // twice (fish 4 sends its own marks beside Orbit's). Keep one block.
                if let Some(active) = self
                    .active_block_idx
                    .and_then(|idx| self.blocks.get_mut(idx))
                {
                    if active.output_start_line == Some(cur_line)
                        && active.output_start_col == cur_col
                    {
                        active.command = cleaned;
                        return (true, false, None);
                    }
                }

                let mut finished = false;
                if self.active_block_idx.is_some() {
                    self.finish_active_block(emulator, None, None, now);
                    finished = true;
                }

                let mut block = CommandBlock::new_at(cleaned, now);
                block.cwd = self.current_cwd.clone();
                block.prompt_start_line = self
                    .pending_prompt_start_line
                    .take()
                    .or_else(|| self.pending_command_start.map(|(l, _)| l))
                    .or(Some(cur_line));
                block.command_start_line = self.pending_command_start.take().map(|(l, _)| l);
                block.output_start_line = Some(cur_line);
                block.output_start_col = cur_col;

                self.push_block(block);
                self.note_command(emulator);
                (true, finished, None)
            }
            Osc133Event::CommandFinished {
                exit_code,
                duration_us,
            } => {
                if emulator.is_alt_screen() {
                    return (false, false, None);
                }
                self.progress = None;
                if self.active_block_idx.is_some() {
                    self.finish_active_block(emulator, exit_code, duration_us, now);
                    (true, true, None)
                } else {
                    (false, false, None)
                }
            }
            Osc133Event::Text(_) => (false, false, None),
        }
    }

    fn push_block(&mut self, block: CommandBlock) {
        if self.blocks.len() >= MAX_TRACKED_BLOCKS {
            self.blocks.remove(0);
            self.active_block_idx = self.active_block_idx.and_then(|i| i.checked_sub(1));
            self.selected_block_idx = self.selected_block_idx.and_then(|i| i.checked_sub(1));
        }
        self.blocks.push(block);
        let new_idx = self.blocks.len() - 1;
        self.active_block_idx = Some(new_idx);
        self.selected_block_idx = Some(new_idx);
    }

    fn finish_active_block(
        &mut self,
        emulator: &TerminalEmulator,
        exit_code: Option<i32>,
        duration_us: Option<u64>,
        now: DateTime<Utc>,
    ) {
        let Some(idx) = self.active_block_idx.take() else {
            return;
        };
        let Some(block) = self.blocks.get_mut(idx) else {
            return;
        };

        let finished = block.id;
        let cur_line = emulator.cursor_abs_line();
        let cur_col = emulator.cursor_column();
        let end_line_excl = if cur_col > 0 { cur_line + 1 } else { cur_line };

        // If `C` arrived before the prompt's trailing newline (e.g. before a shell echoes Enter),
        // advance output_start_line past the empty tail of the command line.
        if block.output_start_col > 0 {
            if let Some(start_l) = block.output_start_line {
                if !emulator.line_has_content_from(start_l, block.output_start_col)
                    && end_line_excl > start_l
                {
                    block.output_start_line = Some(start_l + 1);
                    block.output_start_col = 0;
                }
            }
        }

        // Detached blocks (grid cleared mid-run) stay detached.
        if let Some(start_l) = block.output_start_line {
            block.output_end_line = Some(end_line_excl.max(start_l));
        }

        if let Some(extracted) = extract_block_output_from_grid(emulator, block) {
            block.output = extracted;
        }
        if cur_col > 0
            && block
                .output_start_line
                .is_some_and(|start| start <= cur_line)
        {
            let blocks = &self.blocks;
            self.open_ends
                .retain(|id, _| blocks.iter().any(|b| b.id == *id));
            self.open_ends.insert(finished, cur_col);
        }
        let Some(block) = self.blocks.get_mut(idx) else {
            return;
        };
        block.finish_at_with_duration(exit_code, now, duration_us);
    }

    /// Extract the output text of `block` directly from the `alacritty_terminal` grid/scrollback,
    /// falling back to the snapshotted `block.output` if its lines were evicted from scrollback.
    pub fn extract_block_output(
        &self,
        emulator: &TerminalEmulator,
        block: &CommandBlock,
    ) -> String {
        if self.overwritten.contains(&block.id) {
            return block.output.clone();
        }
        extract_block_output_from_grid(emulator, block).unwrap_or_else(|| block.output.clone())
    }

    /// Select the previous (older) block. Returns the newly selected block if any.
    pub fn select_prev(&mut self) -> Option<&CommandBlock> {
        if self.blocks.is_empty() {
            self.selected_block_idx = None;
            return None;
        }
        let next = match self.selected_block_idx {
            Some(idx) => idx.saturating_sub(1),
            None => self.blocks.len() - 1,
        };
        self.selected_block_idx = Some(next);
        self.blocks.get(next)
    }

    /// Select the next (newer) block. Returns the newly selected block if any.
    pub fn select_next(&mut self) -> Option<&CommandBlock> {
        if self.blocks.is_empty() {
            self.selected_block_idx = None;
            return None;
        }
        let last = self.blocks.len() - 1;
        let next = match self.selected_block_idx {
            Some(idx) => (idx + 1).min(last),
            None => last,
        };
        self.selected_block_idx = Some(next);
        self.blocks.get(next)
    }

    /// Flip the favorite mark of `id`. Returns the new state, or `None` if the block is gone.
    pub fn toggle_bookmark(&mut self, id: BlockId) -> Option<bool> {
        let block = self.blocks.iter_mut().find(|b| b.id == id)?;
        block.bookmarked = !block.bookmarked;
        Some(block.bookmarked)
    }

    /// Select the next favorite block after the selected one (older when `older`), wrapping
    /// around. Returns the newly selected block, or `None` when no block is a favorite.
    pub fn select_bookmarked(&mut self, older: bool) -> Option<&CommandBlock> {
        let marked: Vec<usize> = self
            .blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| b.bookmarked)
            .map(|(idx, _)| idx)
            .collect();
        let first = *marked.first()?;
        let last = *marked.last()?;
        let next = match (self.selected_block_idx, older) {
            (Some(cur), true) => marked
                .iter()
                .rev()
                .copied()
                .find(|&i| i < cur)
                .unwrap_or(last),
            (Some(cur), false) => marked.iter().copied().find(|&i| i > cur).unwrap_or(first),
            (None, true) => last,
            (None, false) => first,
        };
        self.selected_block_idx = Some(next);
        self.blocks.get(next)
    }

    /// Select the block whose visual span covers `abs_line`. Returns `true` if selection changed.
    pub fn select_at_abs_line(&mut self, abs_line: i64, cursor_abs_line: i64) -> bool {
        let found = self.blocks.iter().enumerate().rev().find_map(|(idx, b)| {
            let (start, end_excl) = block_visual_span(b, cursor_abs_line);
            (abs_line >= start && abs_line < end_excl).then_some(idx)
        });

        if let Some(idx) = found {
            let changed = self.selected_block_idx != Some(idx);
            self.selected_block_idx = Some(idx);
            changed
        } else {
            false
        }
    }

    pub fn clear(&mut self) {
        self.blocks.clear();
        self.active_block_idx = None;
        self.selected_block_idx = None;
        self.pending_prompt_start_line = None;
        self.pending_command_start = None;
        self.pending_command_text = None;
        self.last_history = None;
    }

    /// Restore previously persisted finished blocks (detached from any live PTY grid lines).
    pub fn restore_blocks(&mut self, blocks: Vec<CommandBlock>) {
        self.clear();
        let skip = blocks.len().saturating_sub(MAX_TRACKED_BLOCKS);
        for mut block in blocks.into_iter().skip(skip) {
            detach(&mut block);
            self.blocks.push(block);
        }
        if !self.blocks.is_empty() {
            self.selected_block_idx = Some(self.blocks.len() - 1);
        }
    }
}

/// Tira o bloco da grade: ele continua com a saída guardada, sem linhas para apontar.
fn detach(block: &mut CommandBlock) {
    block.prompt_start_line = None;
    block.command_start_line = None;
    block.output_start_line = None;
    block.output_start_col = 0;
    block.output_end_line = None;
}

/// Visual `[start_abs, end_abs_exclusive)` span of a block (prompt header through last output line).
pub fn block_visual_span(block: &CommandBlock, cursor_abs_line: i64) -> (i64, i64) {
    let start = block
        .prompt_start_line
        .or(block.command_start_line)
        .or(block.output_start_line)
        .unwrap_or(0);
    let end_excl = match block.output_end_line {
        Some(end) => end.max(start + 1),
        None => (cursor_abs_line + 1).max(start + 1),
    };
    (start, end_excl)
}

/// Block whose command header has scrolled above the viewport while its output still fills the
/// top row (Sticky Command Header). `None` when the real header is visible, when no block covers
/// the top row, or when the block has no command text to pin.
pub fn sticky_header_block(
    blocks: &[CommandBlock],
    viewport_top: i64,
    cursor_abs_line: i64,
) -> Option<&CommandBlock> {
    blocks.iter().rev().find(|block| {
        let Some(header) = block.command_start_line.or(block.prompt_start_line) else {
            return false;
        };
        if block.command.trim().is_empty() || header >= viewport_top {
            return false;
        }
        let (_, end_excl) = block_visual_span(block, cursor_abs_line);
        end_excl > viewport_top
    })
}

fn extract_block_output_from_grid(
    emulator: &TerminalEmulator,
    block: &CommandBlock,
) -> Option<String> {
    let mut start_line = block.output_start_line?;
    let mut start_col = block.output_start_col;

    let end_line_excl = match block.output_end_line {
        Some(end) => end,
        None => {
            let cur_line = emulator.cursor_abs_line();
            let cur_col = emulator.cursor_column();
            if cur_col > 0 {
                cur_line + 1
            } else {
                cur_line
            }
        }
    };

    if start_col > 0
        && !emulator.line_has_content_from(start_line, start_col)
        && end_line_excl > start_line
    {
        start_line += 1;
        start_col = 0;
    }

    emulator.extract_lines_text(start_line, start_col, end_line_excl.max(start_line))
}

#[cfg(test)]
mod tests {
    use chrono::Duration;
    use orbit_core::BlockStatus;

    use super::*;

    fn anchored_block(command: &str, prompt: i64, output: i64, end: Option<i64>) -> CommandBlock {
        let mut block = CommandBlock::new(command);
        block.prompt_start_line = Some(prompt);
        block.command_start_line = Some(prompt);
        block.output_start_line = Some(output);
        block.output_end_line = end;
        block
    }

    #[test]
    fn sticky_header_pins_the_block_whose_header_scrolled_away() {
        let blocks = vec![
            anchored_block("ls", 0, 1, Some(3)),
            anchored_block("cargo test", 3, 4, Some(150)),
            anchored_block("git status", 150, 151, Some(155)),
        ];
        // Header of "cargo test" (line 3) is above the viewport, its output covers line 40.
        let pinned = sticky_header_block(&blocks, 40, 160).expect("pinned block");
        assert_eq!(pinned.command, "cargo test");
        // Last output row of the block still at the top: keep it pinned.
        assert_eq!(
            sticky_header_block(&blocks, 149, 160).map(|b| b.command.as_str()),
            Some("cargo test")
        );
        // Next header at the top row: the real header is visible, nothing to pin.
        assert!(sticky_header_block(&blocks, 150, 160).is_none());
    }

    #[test]
    fn sticky_header_hides_when_the_real_header_is_visible() {
        let blocks = vec![anchored_block("cargo build", 10, 11, Some(200))];
        assert!(sticky_header_block(&blocks, 10, 300).is_none());
        assert!(sticky_header_block(&blocks, 0, 300).is_none());
        assert!(sticky_header_block(&blocks, 11, 300).is_some());
    }

    #[test]
    fn sticky_header_follows_running_blocks_and_skips_empty_or_detached_ones() {
        // Running block: no end yet, the cursor line closes the span.
        let running = vec![anchored_block("tail -f log", 5, 6, None)];
        assert!(sticky_header_block(&running, 50, 120).is_some());
        assert!(sticky_header_block(&running, 121, 120).is_none());

        let empty = vec![anchored_block("   ", 5, 6, Some(100))];
        assert!(sticky_header_block(&empty, 50, 120).is_none());

        let mut detached = CommandBlock::new("make");
        detached.output_end_line = Some(100);
        assert!(sticky_header_block(&[detached], 50, 120).is_none());
    }

    #[test]
    fn sticky_header_uses_the_command_line_of_multiline_prompts() {
        // Two-line prompt: prompt at 20, command typed at 21.
        let mut block = anchored_block("npm run dev", 20, 22, Some(300));
        block.command_start_line = Some(21);
        let blocks = vec![block];
        // Prompt line scrolled away but the command line is still the top row.
        assert!(sticky_header_block(&blocks, 21, 400).is_none());
        assert!(sticky_header_block(&blocks, 22, 400).is_some());
    }

    #[test]
    fn a_command_marked_twice_by_the_shell_stays_one_block() {
        let mut emu = TerminalEmulator::new(60, 8, 200);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();

        // fish 4 marks the output start on its own, then Orbit's script sends the
        // command line and marks it again.
        let stream = concat!(
            "\x1b]133;A\x07> \x1b]133;B\x07ls -la\r\n",
            "\x1b]133;C\x07",
            "\x1b]133;E;ls -la\x07\x1b]133;C\x07",
            "total 0\r\n",
            "\x1b]133;D;0\x07\x1b]133;D;0;dur_us=2000\x07",
        );
        tracker.feed_at(&mut emu, stream.as_bytes(), t0);
        assert_eq!(tracker.blocks().len(), 1);
        assert_eq!(tracker.blocks()[0].command, "ls -la");
        assert_eq!(tracker.blocks()[0].status, BlockStatus::Succeeded);
        assert_eq!(
            tracker.extract_block_output(&emu, &tracker.blocks()[0]),
            "total 0"
        );
    }

    #[test]
    fn tracks_block_lifecycle_duration_cwd_and_grid_output_extraction() {
        let mut emu = TerminalEmulator::new(60, 8, 200);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();

        // Single PTY chunk containing CWD, prompt, command, output, and completion
        let stream1 = concat!(
            "\x1b]633;P;Cwd=/home/caio/orbit\x07",
            "\x1b]133;A\x07caio@orbit:~$ \x1b]133;B\x07echo hello world\r\n",
            "\x1b]133;E;echo hello world\x07\x1b]133;C\x07",
            "hello world\r\nsecond line\r\n",
        );
        let r1 = tracker.feed_at(&mut emu, stream1.as_bytes(), t0);
        assert!(r1.blocks_changed);
        assert_eq!(r1.cwd_changed.as_deref(), Some("/home/caio/orbit"));
        assert_eq!(tracker.blocks().len(), 1);
        assert_eq!(tracker.blocks()[0].status, BlockStatus::Running);
        assert_eq!(tracker.blocks()[0].command, "echo hello world");
        assert_eq!(tracker.blocks()[0].cwd.as_deref(), Some("/home/caio/orbit"));

        // Finish block 1.5s later with exit code 0
        let t1 = t0 + Duration::milliseconds(1_500);
        let r2 = tracker.feed_at(&mut emu, b"\x1b]133;D;0\x07", t1);
        assert!(r2.blocks_changed);

        let b0 = &tracker.blocks()[0];
        assert_eq!(b0.status, BlockStatus::Succeeded);
        assert_eq!(b0.exit_code, Some(0));
        assert_eq!(b0.format_duration(t1), "1.5s");
        assert_eq!(b0.output_start_line, Some(1));
        assert_eq!(b0.output_end_line, Some(3));
        assert_eq!(
            tracker.extract_block_output(&emu, b0),
            "hello world\nsecond line"
        );
    }

    #[test]
    fn compacting_history_archives_old_lines_and_keeps_live_anchors() {
        let mut emu = TerminalEmulator::new(40, 4, 1000);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let lines: String = (1..=100).map(|i| format!("{i}\r\n")).collect();
        let cmd1 = format!(
            "\x1b]133;A\x07$ \x1b]133;B\x07seq 1 100\r\n\x1b]133;C\x07{lines}\x1b]133;D;0\x07"
        );
        tracker.feed_at(&mut emu, cmd1.as_bytes(), t0);
        let cmd2 = concat!(
            "\x1b]133;A\x07$ \x1b]133;B\x07missing_bin\r\n",
            "\x1b]133;C\x07missing_bin: command not found\r\n",
            "\x1b]133;D;127\x07\x1b]133;A\x07$ ",
        );
        tracker.feed_at(&mut emu, cmd2.as_bytes(), t0 + Duration::seconds(1));
        let history = emu.history_size();
        assert!(history > 90);

        let report = tracker.compact_history(&mut emu, 3, 1).expect("compacta");
        assert_eq!(report.lines, history - 3);
        assert_eq!(emu.history_size(), 3);
        assert_eq!(emu.archive().lines(), history - 3);
        assert!(emu.archive().text().starts_with("$ seq 1 100\n1\n2\n"));

        // Bloco antigo: desligado da grade, mas a saída continua disponível.
        let b0 = &tracker.blocks()[0];
        assert!(b0.output_start_line.is_none());
        assert_eq!(tracker.extract_block_output(&emu, b0).lines().count(), 100);
        // Bloco recente: âncoras deslocadas e extração exata.
        let b1 = &tracker.blocks()[1];
        assert!(b1.output_start_line.is_some());
        assert_eq!(
            tracker.extract_block_output(&emu, b1),
            "missing_bin: command not found"
        );

        // Mais saída não é confundida com um `clear`.
        tracker.feed_at(&mut emu, b"echo oi\r\noi\r\n", t0 + Duration::seconds(2));
        assert!(tracker.blocks()[1].output_start_line.is_some());
        assert!(!emu.archive().is_empty());

        // Pouco histórico: nada a compactar.
        assert!(tracker.compact_history(&mut emu, 500, 1).is_none());
        assert!(tracker.compact_history(&mut emu, 0, 1000).is_none());

        // `clear` (ESC[3J) descarta o arquivo junto com o histórico.
        tracker.feed_at(&mut emu, b"\x1b[H\x1b[2J\x1b[3J", t0 + Duration::seconds(3));
        assert!(emu.archive().is_empty());
    }

    #[test]
    fn compacting_keeps_the_start_of_a_running_command() {
        let mut emu = TerminalEmulator::new(40, 4, 1000);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let old: String = (1..=50).map(|i| format!("velho {i}\r\n")).collect();
        tracker.feed_at(&mut emu, old.as_bytes(), t0);
        let running: String = (1..=50).map(|i| format!("log {i}\r\n")).collect();
        let cmd = format!("\x1b]133;A\x07$ \x1b]133;B\x07servidor\r\n\x1b]133;C\x07{running}");
        tracker.feed_at(&mut emu, cmd.as_bytes(), t0);
        let start = tracker.blocks()[0].prompt_start_line.unwrap();

        let report = tracker.compact_history(&mut emu, 0, 1).expect("compacta");
        assert_eq!(report.lines as i64, start);
        assert_eq!(tracker.blocks()[0].prompt_start_line, Some(0));
        tracker.feed_at(&mut emu, b"fim\r\n\x1b]133;D;0\x07", t0);
        let out = tracker.extract_block_output(&emu, &tracker.blocks()[0]);
        assert!(out.starts_with("log 1\n"));
        assert!(out.ends_with("log 50\nfim"));
    }

    #[test]
    fn extracts_output_from_scrollback_after_many_new_lines_and_handles_nonzero_exit() {
        let mut emu = TerminalEmulator::new(40, 4, 200);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();

        // Block 1 (succeeds and gets pushed deep into scrollback)
        let cmd1 = concat!(
            "\x1b]7;file://localhost/tmp/project\x07",
            "\x1b]133;A\x07$ \x1b]133;B\x07seq 1 6\r\n",
            "\x1b]133;E;seq 1 6\x07\x1b]133;C\x07",
            "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n",
            "\x1b]133;D;0\x07",
        );
        tracker.feed_at(&mut emu, cmd1.as_bytes(), t0);

        // Block 2 (fails with exit code 127)
        let cmd2 = concat!(
            "\x1b]133;A\x07$ \x1b]133;B\x07missing_bin\r\n",
            "\x1b]133;E;missing_bin\x07\x1b]133;C\x07",
            "missing_bin: command not found\r\n",
            "\x1b]133;D;127\x07",
        );
        tracker.feed_at(&mut emu, cmd2.as_bytes(), t0 + Duration::seconds(2));

        assert_eq!(tracker.blocks().len(), 2);
        assert!(emu.history_size() >= 4);

        // First block is now in scrollback; extraction must still return exact lines
        let b0 = &tracker.blocks()[0];
        assert_eq!(b0.cwd.as_deref(), Some("/tmp/project"));
        assert_eq!(tracker.extract_block_output(&emu, b0), "1\n2\n3\n4\n5\n6");

        let b1 = &tracker.blocks()[1];
        assert_eq!(b1.status, BlockStatus::Failed(127));
        assert_eq!(b1.exit_code, Some(127));
        assert_eq!(
            tracker.extract_block_output(&emu, b1),
            "missing_bin: command not found"
        );

        // Navigation selects newest by default, Ctrl+Up moves to b0, Ctrl+Down back to b1
        assert_eq!(tracker.selected_index(), Some(1));
        assert_eq!(tracker.select_prev().unwrap().command, "seq 1 6");
        assert_eq!(tracker.selected_index(), Some(0));
        assert_eq!(tracker.select_next().unwrap().command, "missing_bin");
        assert_eq!(tracker.selected_index(), Some(1));
    }

    #[test]
    fn handles_pre_newline_command_executed_like_powershell_psreadline() {
        let mut emu = TerminalEmulator::new(60, 6, 100);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();

        // PowerShell AddToHistoryHandler emits 133;E and 133;C BEFORE \r\n moves to line 1
        let ps_stream = concat!(
            "\x1b]633;P;Cwd=C:\\x5cUsers\\x5cCaio\x07",
            "\x1b]133;A\x07PS C:\\Users\\Caio> \x1b]133;B\x07Get-Location",
            "\x1b]133;E;Get-Location\x07\x1b]133;C\x07\r\n",
            "C:\\Users\\Caio\r\n",
            "\x1b]133;D;0\x07",
        );
        tracker.feed_at(&mut emu, ps_stream.as_bytes(), t0);

        assert_eq!(tracker.blocks().len(), 1);
        let b = &tracker.blocks()[0];
        assert_eq!(b.command, "Get-Location");
        assert_eq!(b.cwd.as_deref(), Some(r"C:\Users\Caio"));
        assert_eq!(tracker.extract_block_output(&emu, b), r"C:\Users\Caio");
    }

    #[test]
    fn falls_back_to_grid_command_text_when_osc_e_is_absent_and_ignores_alt_screen() {
        let mut emu = TerminalEmulator::new(60, 6, 100);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();

        let stream = concat!(
            "\x1b]133;A\x07$ \x1b]133;B\x07uname -a\r\n",
            "\x1b]133;C\x07",
            "Linux orbit 6.8\r\n",
            "\x1b]133;D;0\x07",
        );
        tracker.feed_at(&mut emu, stream.as_bytes(), t0);
        assert_eq!(tracker.blocks().len(), 1);
        assert_eq!(tracker.blocks()[0].command, "uname -a");
        assert_eq!(
            tracker.extract_block_output(&emu, &tracker.blocks()[0]),
            "Linux orbit 6.8"
        );

        // Entering alt-screen (vim/htop) must not create spurious blocks
        let alt_stream =
            "\x1b[?1049h\x1b]133;E;inside-tui\x07\x1b]133;C\x07hi\x1b]133;D;0\x07\x1b[?1049l";
        tracker.feed_at(&mut emu, alt_stream.as_bytes(), t0);
        assert_eq!(tracker.blocks().len(), 1);
    }

    #[test]
    fn pager_on_alt_screen_stays_out_of_the_block_and_blocks_resume_after_exit() {
        let mut emu = TerminalEmulator::new(60, 6, 100);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();

        // `git log` starts and hands the screen to `less` (alt-screen), split across PTY reads.
        tracker.feed_at(
            &mut emu,
            b"\x1b]133;A\x07$ \x1b]133;B\x07git log\r\n\x1b]133;C\x07\x1b[?1049h",
            t0,
        );
        assert!(emu.is_alt_screen());
        assert_eq!(tracker.blocks().len(), 1);
        assert_eq!(tracker.blocks()[0].status, BlockStatus::Running);

        tracker.feed_at(
            &mut emu,
            b"\x1b[H\x1b[2Jcommit abc123\r\nAuthor: Orbit\r\n...skipping 1 line\r\n:",
            t0,
        );
        // Stray prompt markers while the pager owns the screen are ignored.
        tracker.feed_at(&mut emu, b"\x1b]133;A\x07\x1b]133;D;0\x07", t0);
        assert_eq!(tracker.blocks().len(), 1);
        assert_eq!(tracker.blocks()[0].status, BlockStatus::Running);

        // Quit the pager: back to the primary screen, command finishes, next prompt opens.
        tracker.feed_at(
            &mut emu,
            b"\x1b[?1049l\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07",
            t0 + Duration::milliseconds(800),
        );
        assert!(!emu.is_alt_screen());
        let block = &tracker.blocks()[0];
        assert_ne!(block.status, BlockStatus::Running);
        let output = tracker.extract_block_output(&emu, block);
        assert!(
            !output.contains("skipping") && !output.contains("commit abc123"),
            "pager screen leaked into the block: {output:?}"
        );

        // Input right after the pager lands in a fresh block with its own output.
        tracker.feed_at(
            &mut emu,
            b"echo ok\r\n\x1b]133;C\x07ok\r\n\x1b]133;D;0\x07",
            t0 + Duration::seconds(1),
        );
        assert_eq!(tracker.blocks().len(), 2);
        assert_eq!(tracker.blocks()[1].command, "echo ok");
        assert_eq!(
            tracker.extract_block_output(&emu, &tracker.blocks()[1]),
            "ok"
        );
    }

    #[test]
    fn restores_persisted_blocks_detached_from_grid_and_preserves_output_navigation() {
        let emu = TerminalEmulator::new(60, 8, 100);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();

        let mut b1 = CommandBlock::new_at("git status", t0);
        b1.output = "On branch main\nnothing to commit".to_string();
        b1.output_start_line = Some(4);
        b1.finish_at(Some(0), t0 + Duration::milliseconds(120));

        let mut b2 = CommandBlock::new_at("cargo check", t0 + Duration::seconds(2));
        b2.output = "Finished dev profile".to_string();
        b2.finish_at(Some(0), t0 + Duration::seconds(5));

        tracker.restore_blocks(vec![b1, b2]);
        assert_eq!(tracker.blocks().len(), 2);
        assert_eq!(tracker.selected_index(), Some(1));
        assert_eq!(tracker.blocks()[0].output_start_line, None);
        assert_eq!(
            tracker.extract_block_output(&emu, &tracker.blocks()[0]),
            "On branch main\nnothing to commit"
        );
        assert_eq!(tracker.select_prev().unwrap().command, "git status");
        assert_eq!(tracker.select_next().unwrap().command, "cargo check");
    }

    #[test]
    fn one_second_command_never_reports_zero_ms() {
        let mut emu = TerminalEmulator::new(60, 8, 200);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();

        tracker.feed_at(
            &mut emu,
            concat!(
                "\x1b]133;A\x07$ \x1b]133;B\x07sleep 1\r\n",
                "\x1b]133;E;sleep 1\x07\x1b]133;C\x07",
            )
            .as_bytes(),
            t0,
        );
        // D arrives 1.2s later, immediately followed by the next prompt (A) in the same chunk.
        let t1 = t0 + Duration::milliseconds(1_200);
        tracker.feed_at(&mut emu, b"\x1b]133;D;0\x07\x1b]133;A\x07$ ", t1);

        let block = &tracker.blocks()[0];
        assert_eq!(block.finished_at, Some(t1));
        assert_eq!(block.format_duration(t1 + Duration::seconds(30)), "1.2s");
    }
    /// The UI drains several PTY reads in one batch; each read must be fed with the time it
    /// was read, so a fast command's C and D markers do not collapse to a single instant.
    #[test]
    fn fast_command_in_one_drained_batch_keeps_per_chunk_duration() {
        let mut emu = TerminalEmulator::new(60, 8, 200);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();

        // Reads as stamped by the PTY reader thread: C at t0, output + D + next prompt 7ms later.
        let chunks = [
            (
                t0,
                "\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;E;ls\x07\x1b]133;C\x07",
            ),
            (
                t0 + Duration::milliseconds(7),
                "a.txt\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ ",
            ),
        ];
        for (at, bytes) in chunks {
            tracker.feed_at(&mut emu, bytes.as_bytes(), at);
        }

        let block = &tracker.blocks()[0];
        assert_eq!(block.started_at, t0);
        assert_eq!(block.finished_at, Some(t0 + Duration::milliseconds(7)));
        assert_eq!(block.format_duration(t0 + Duration::hours(1)), "7ms");
    }

    /// Markers that genuinely share one read share one instant: the duration is the real
    /// measured value (0ms), never rewritten to a fake minimum.
    #[test]
    fn markers_in_same_chunk_share_instant_without_fake_minimum() {
        let mut emu = TerminalEmulator::new(60, 8, 200);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        tracker.feed_at(
            &mut emu,
            "\x1b]133;A\x07$ \x1b]133;B\x07:\r\n\x1b]133;E;:\x07\x1b]133;C\x07\x1b]133;D;0\x07\x1b]133;A\x07$ "
                .as_bytes(),
            t0,
        );
        let block = &tracker.blocks()[0];
        assert_eq!(block.format_duration(t0 + Duration::hours(1)), "0ms");

        tracker.clear();
        tracker.feed_at(
            &mut emu,
            "\x1b]133;A\x07$ \x1b]133;B\x07:\r\n\x1b]133;E;:\x07\x1b]133;C\x07\x1b]133;D;0;dur_us=450\x07\x1b]133;A\x07$ "
                .as_bytes(),
            t0,
        );
        let measured = &tracker.blocks()[0];
        assert_eq!(measured.duration_us, Some(450));
        assert_eq!(measured.format_duration(t0 + Duration::hours(1)), "<1ms");
    }

    fn run_cmd(
        tracker: &mut BlockTracker,
        emu: &mut TerminalEmulator,
        cmd: &str,
        out: &str,
        t: DateTime<Utc>,
    ) {
        let stream = format!(
            "\x1b]133;A\x07$ \x1b]133;B\x07{cmd}\r\n\x1b]133;E;{cmd}\x07\x1b]133;C\x07{out}\x1b]133;D;0\x07"
        );
        tracker.feed_at(emu, stream.as_bytes(), t);
    }

    #[test]
    fn scrollback_drop_detaches_blocks_and_new_blocks_anchor_correctly() {
        let mut emu = TerminalEmulator::new(40, 6, 200);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        run_cmd(&mut tracker, &mut emu, "echo um", "um\r\n", t0);
        run_cmd(&mut tracker, &mut emu, "echo dois", "dois\r\n", t0);
        run_cmd(&mut tracker, &mut emu, "seq 1 20", &"x\r\n".repeat(20), t0);
        assert!(emu.history_size() > 0);
        assert!(tracker
            .blocks()
            .iter()
            .all(|b| b.output_start_line.is_some()));

        // `clear`: command runs, shell emits H, 2J, 3J before the D marker.
        let stream = concat!(
            "\x1b]133;A\x07$ \x1b]133;B\x07clear\r\n\x1b]133;E;clear\x07\x1b]133;C\x07",
            "\x1b[H\x1b[2J\x1b[3J\x1b]133;D;0\x07",
        );
        let r = tracker.feed_at(&mut emu, stream.as_bytes(), t0);
        assert!(r.blocks_changed);
        assert_eq!(emu.history_size(), 0);
        assert_eq!(tracker.blocks().len(), 4);
        for b in tracker.blocks() {
            assert!(b.prompt_start_line.is_none());
            assert!(b.command_start_line.is_none());
            assert!(b.output_start_line.is_none());
            assert!(b.output_end_line.is_none());
        }
        // Snapshotted output survives for finished blocks.
        assert_eq!(tracker.blocks()[0].output.trim(), "um");

        // New block after the clear is anchored to the fresh grid.
        run_cmd(&mut tracker, &mut emu, "ls", "a b\r\n", t0);
        let b = tracker.blocks().last().unwrap();
        assert_eq!(b.command, "ls");
        assert_eq!(b.prompt_start_line, Some(0));
        assert_eq!(b.output_start_line, Some(1));
        assert_eq!(b.output_end_line, Some(2));
        assert_eq!(tracker.extract_block_output(&emu, b), "a b");
    }

    #[test]
    fn growing_scrollback_keeps_anchors() {
        let mut emu = TerminalEmulator::new(40, 4, 200);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        run_cmd(&mut tracker, &mut emu, "echo um", "um\r\n", t0);
        // ESC[2J alone pushes the screen into scrollback: anchors stay valid.
        tracker.feed_at(&mut emu, b"\x1b[H\x1b[2J", t0);
        assert_eq!(tracker.blocks()[0].output_start_line, Some(1));
    }

    #[test]
    fn clear_with_empty_scrollback_detaches_blocks_even_when_split_across_reads() {
        let mut emu = TerminalEmulator::new(40, 10, 200);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        run_cmd(&mut tracker, &mut emu, "echo um", "um\r\n", t0);
        run_cmd(&mut tracker, &mut emu, "echo dois", "dois\r\n", t0);
        assert_eq!(emu.history_size(), 0);

        // 2J pushes the screen into history and 3J drops it again: net history stays 0.
        tracker.feed_at(
            &mut emu,
            b"\x1b]133;A\x07$ \x1b]133;B\x07clear\r\n\x1b]133;E;clear\x07\x1b]133;C\x07\x1b[H\x1b[2J\x1b[",
            t0,
        );
        // Anchors are still valid here: only 2J happened so far.
        assert!(tracker.blocks()[0].output_start_line.is_some());
        let r = tracker.feed_at(&mut emu, b"3J\x1b]133;D;0\x07", t0);
        assert!(r.blocks_changed);
        assert!(tracker
            .blocks()
            .iter()
            .all(|b| b.output_start_line.is_none() && b.prompt_start_line.is_none()));
        assert_eq!(tracker.blocks().len(), 3);

        run_cmd(&mut tracker, &mut emu, "ls", "a\r\n", t0);
        let b = tracker.blocks().last().unwrap();
        assert_eq!(b.prompt_start_line, Some(0));
        assert_eq!(b.output_start_line, Some(1));
        assert_eq!(tracker.extract_block_output(&emu, b), "a");
    }

    #[test]
    fn alt_screen_with_scrollback_keeps_block_anchors() {
        let mut emu = TerminalEmulator::new(40, 6, 200);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        run_cmd(&mut tracker, &mut emu, "echo um", "um\r\n", t0);
        run_cmd(&mut tracker, &mut emu, "seq 1 20", &"x\r\n".repeat(20), t0);
        let history_before = emu.history_size();
        assert!(history_before > 0);
        let anchors = |t: &BlockTracker| -> Vec<_> {
            t.blocks()
                .iter()
                .map(|b| {
                    (
                        b.prompt_start_line,
                        b.command_start_line,
                        b.output_start_line,
                        b.output_end_line,
                    )
                })
                .collect()
        };
        let before = anchors(&tracker);
        assert!(before.iter().all(|a| a.2.is_some()));

        // Pager: enter alt screen (history of the active grid drops to 0), draw, even send
        // ESC[3J inside it, then leave.
        let r = tracker.feed_at(&mut emu, b"\x1b[?1049h\x1b[H\x1b[2J\x1b[3Jpage 1\r\n:", t0);
        assert!(emu.is_alt_screen());
        assert!(!r.blocks_changed);
        assert_eq!(anchors(&tracker), before);
        let r = tracker.feed_at(&mut emu, b"\x1b[?1049l", t0);
        assert!(!emu.is_alt_screen());
        assert!(!r.blocks_changed);
        assert_eq!(emu.history_size(), history_before);
        assert_eq!(anchors(&tracker), before);

        // A later main-screen feed still sees no drop.
        tracker.feed_at(&mut emu, b"$ ", t0);
        assert_eq!(anchors(&tracker), before);
        assert_eq!(
            tracker.extract_block_output(&emu, &tracker.blocks()[0]),
            "um"
        );
    }

    #[test]
    fn progress_osc94_is_tracked_cleared_and_keeps_anchors() {
        let mut emu = TerminalEmulator::new(40, 6, 200);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        assert!(tracker.progress().is_none());
        tracker.feed_at(
            &mut emu,
            b"\x1b]133;A\x07$ \x1b]133;B\x07build\r\n\x1b]133;E;build\x07\x1b]133;C\x07",
            t0,
        );
        let anchors = |t: &BlockTracker| {
            let b = &t.blocks()[0];
            (
                b.prompt_start_line,
                b.command_start_line,
                b.output_start_line,
            )
        };
        let before = anchors(&tracker);

        tracker.feed_at(&mut emu, b"\x1b]9;4;1;40\x07", t0);
        assert_eq!(
            tracker.progress(),
            Some(CommandProgress {
                state: ProgressState::Normal,
                percent: Some(40)
            })
        );
        tracker.feed_at(&mut emu, b"\x1b]9;4;2;40\x07", t0);
        assert_eq!(tracker.progress().unwrap().state, ProgressState::Error);
        tracker.feed_at(&mut emu, b"\x1b]9;4;3\x07", t0);
        assert_eq!(tracker.progress().unwrap().percent, None);
        assert_eq!(anchors(&tracker), before);

        // State 0 clears.
        tracker.feed_at(&mut emu, b"\x1b]9;4;0\x07", t0);
        assert!(tracker.progress().is_none());

        // Finishing the command clears it too.
        tracker.feed_at(&mut emu, b"\x1b]9;4;1;90\x07", t0);
        assert!(tracker.progress().is_some());
        tracker.feed_at(&mut emu, b"\x1b]133;D;0\x07", t0);
        assert!(tracker.progress().is_none());

        // A plain OSC 9 notification does not create progress.
        tracker.feed_at(&mut emu, b"\x1b]9;done\x07", t0);
        assert!(tracker.progress().is_none());
    }

    #[test]
    fn progress_is_cleared_by_next_prompt_when_command_never_sent_d() {
        let mut emu = TerminalEmulator::new(40, 6, 200);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        tracker.feed_at(&mut emu, b"\x1b]9;4;1;10\x07", t0);
        assert!(tracker.progress().is_some());
        tracker.feed_at(&mut emu, b"\x1b]133;A\x07$ ", t0);
        assert!(tracker.progress().is_none());
    }

    #[test]
    fn bookmarks_toggle_and_cycle_in_both_directions() {
        let mut tracker = BlockTracker::new();
        let blocks: Vec<CommandBlock> = (0..5)
            .map(|n| {
                let mut b = CommandBlock::new(format!("cmd {n}"));
                b.status = BlockStatus::Succeeded;
                b
            })
            .collect();
        let ids: Vec<BlockId> = blocks.iter().map(|b| b.id).collect();
        tracker.restore_blocks(blocks);
        assert!(tracker.select_bookmarked(true).is_none());

        assert_eq!(tracker.toggle_bookmark(ids[1]), Some(true));
        assert_eq!(tracker.toggle_bookmark(ids[3]), Some(true));
        // Selection starts on the newest block, so going back lands on #3, then #1, then wraps.
        assert_eq!(tracker.select_bookmarked(true).unwrap().id, ids[3]);
        assert_eq!(tracker.select_bookmarked(true).unwrap().id, ids[1]);
        assert_eq!(tracker.select_bookmarked(true).unwrap().id, ids[3]);
        assert_eq!(tracker.select_bookmarked(false).unwrap().id, ids[1]);
        assert_eq!(tracker.select_bookmarked(false).unwrap().id, ids[3]);

        assert_eq!(tracker.toggle_bookmark(ids[3]), Some(false));
        assert_eq!(tracker.select_bookmarked(false).unwrap().id, ids[1]);
        assert!(tracker.toggle_bookmark(CommandBlock::new("x").id).is_none());
    }

    /// Três comandos, o segundo com uma linha de saída que quebra em telas estreitas.
    fn with_a_long_line(cols: u16, rows: u16) -> (TerminalEmulator, BlockTracker) {
        let mut emu = TerminalEmulator::new(cols, rows, 1000);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let long = "abcdefghij".repeat(9);
        for (command, output) in [
            ("ls", "a.txt\r\nb.txt\r\n".to_string()),
            ("cat longo", format!("{long}\r\nfim\r\n")),
            ("pwd", "/casa\r\n".to_string()),
        ] {
            let bytes = format!(
                "\x1b]133;A\x07$ \x1b]133;B\x07{command}\r\n\x1b]133;C\x07{output}\x1b]133;D;0\x07"
            );
            tracker.feed_at(&mut emu, bytes.as_bytes(), t0);
        }
        tracker.feed_at(&mut emu, b"\x1b]133;A\x07$ \x1b]133;B\x07", t0);
        (emu, tracker)
    }

    /// Texto da linha do prompt e saída de cada bloco, lidos da grade de agora.
    fn seen(emu: &TerminalEmulator, tracker: &BlockTracker) -> Vec<(String, String)> {
        let rows = emu.searchable_rows();
        tracker
            .blocks()
            .iter()
            .map(|b| {
                let at = b.prompt_start_line.expect("bloco na grade") as usize;
                let output = extract_block_output_from_grid(emu, b).expect("saida na grade");
                (rows[at].1.clone(), output.replace('\n', ""))
            })
            .collect()
    }

    fn expected() -> Vec<(String, String)> {
        let long = "abcdefghij".repeat(9);
        vec![
            ("$ ls".into(), "a.txtb.txt".into()),
            ("$ cat longo".into(), format!("{long}fim")),
            ("$ pwd".into(), "/casa".into()),
        ]
    }

    #[test]
    fn blocks_follow_their_text_when_the_width_changes() {
        let (mut emu, mut tracker) = with_a_long_line(120, 6);
        assert_eq!(seen(&emu, &tracker), expected());
        for (cols, rows) in [(40, 6), (17, 6), (33, 9), (200, 6), (40, 30), (120, 3)] {
            tracker.resize(&mut emu, cols, rows, &[]).expect("mudou");
            assert_eq!(seen(&emu, &tracker), expected(), "{cols}x{rows}");
            assert_eq!(
                tracker.prompt_input_start(),
                Some((emu.cursor_abs_line(), 2)),
                "{cols}x{rows}"
            );
        }
        assert!(tracker.resize(&mut emu, 120, 3, &[]).is_none());
    }

    #[test]
    fn output_after_a_wider_or_taller_window_is_not_taken_for_a_clear() {
        let (mut emu, mut tracker) = with_a_long_line(20, 4);
        let archived = tracker.compact_history(&mut emu, 8, 1);
        assert!(archived.is_none() || !emu.archive().is_empty());
        let on_grid = |t: &BlockTracker| {
            t.blocks()
                .iter()
                .filter(|b| b.prompt_start_line.is_some())
                .count()
        };
        let before = on_grid(&tracker);
        assert!(before > 0);
        tracker.resize(&mut emu, 120, 40, &[]);
        let kept = emu.archive().lines();
        tracker.feed_at(
            &mut emu,
            b"echo",
            DateTime::from_timestamp(1_700_000_009, 0).unwrap(),
        );
        assert_eq!(on_grid(&tracker), before);
        assert_eq!(emu.archive().lines(), kept);
    }

    #[test]
    fn blocks_follow_their_text_when_resized_inside_a_full_screen_program() {
        let (mut emu, mut tracker) = with_a_long_line(120, 6);
        let t0 = DateTime::from_timestamp(1_700_000_010, 0).unwrap();
        tracker.feed_at(&mut emu, b"\x1b[?1049h\x1b[2Jtela cheia", t0);
        tracker.resize(&mut emu, 30, 8, &[]).expect("mudou");
        assert!(emu.is_alt_screen());
        assert!(emu
            .searchable_rows()
            .iter()
            .any(|r| r.1.contains("tela cheia")));
        tracker.feed_at(&mut emu, b"\x1b[?1049l", t0);
        assert_eq!(seen(&emu, &tracker), expected());
    }

    #[test]
    fn output_without_a_final_line_break_shares_its_last_line_with_the_prompt() {
        let mut emu = TerminalEmulator::new(20, 10, 100);
        let mut tracker = BlockTracker::new();
        let run = |text: &str| {
            format!("\x1b]133;A\x07$ \x1b]133;B\x07c\r\n\x1b]133;E;c\x07\x1b]133;C\x07{text}\x1b]133;D;0\x07")
        };
        tracker.feed(&mut emu, run("inteira\r\n").as_bytes());
        tracker.feed(&mut emu, run(&"x".repeat(25)).as_bytes());
        tracker.feed(&mut emu, b"\x1b]133;A\x07$ \x1b]133;B\x07");
        let [whole, open] = [0, 1].map(|i| tracker.blocks()[i].id);
        assert_eq!(tracker.open_end(whole), None);
        assert_eq!(tracker.open_end(open), Some(5));
        // `$ c`, two rows of x; the prompt is in the second one.
        assert_eq!(tracker.blocks()[1].output_end_line, Some(5));
        assert_eq!(emu.cursor_abs_line(), 4);

        // With a command after it, the line stays shared wherever it goes.
        tracker.feed(
            &mut emu,
            b"d\r\n\x1b]133;E;d\x07\x1b]133;C\x07ok\r\n\x1b]133;D;0\x07",
        );
        tracker.resize(&mut emu, 40, 10, &[]);
        assert_eq!(tracker.open_end(open), Some(25));
        assert_eq!(tracker.blocks()[1].output_end_line, Some(4));

        tracker.resize(&mut emu, 8, 10, &[]);
        let next = tracker.blocks()[2].prompt_start_line.unwrap();
        assert_eq!(tracker.blocks()[1].output_end_line, Some(next + 1));
        assert_eq!(tracker.open_end(open), Some(1));

        // At the prompt, the shell draws over the end of the output: the saved text counts.
        let mut emu = TerminalEmulator::new(20, 10, 100);
        let mut tracker = BlockTracker::new();
        tracker.feed(&mut emu, run(&"x".repeat(25)).as_bytes());
        tracker.feed(&mut emu, b"\x1b]133;A\x07$ \x1b]133;B\x07");
        tracker.resize(&mut emu, 40, 10, &[]);
        tracker.feed(&mut emu, b"\r$ \x1b[K");
        let block = &tracker.blocks()[0];
        assert_eq!(tracker.open_end(block.id), None);
        assert_eq!(block.output_end_line, Some(1));
        assert_eq!(tracker.extract_block_output(&emu, block), "x".repeat(25));
    }

    #[test]
    fn a_running_block_and_wide_characters_keep_their_place() {
        let mut emu = TerminalEmulator::new(80, 6, 1000);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let wide = "漢字".repeat(17);
        tracker.feed_at(&mut emu, format!("{wide}\r\n").as_bytes(), t0);
        tracker.feed_at(
            &mut emu,
            b"\x1b]133;A\x07$ \x1b]133;B\x07make\r\n\x1b]133;C\x07um\r\n",
            t0,
        );
        for cols in [33, 21, 80] {
            tracker.resize(&mut emu, cols, 6, &[]).expect("mudou");
            let b = &tracker.blocks()[0];
            assert_eq!(
                emu.searchable_rows()[b.prompt_start_line.unwrap() as usize].1,
                "$ make"
            );
        }
        tracker.feed_at(&mut emu, b"dois\r\n\x1b]133;D;0\x07", t0);
        assert_eq!(tracker.blocks()[0].output, "um\ndois");
    }

    #[test]
    fn blocks_pushed_out_of_the_history_by_a_narrow_window_let_go_of_the_grid() {
        let mut emu = TerminalEmulator::new(100, 4, 12);
        let mut tracker = BlockTracker::new();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        for i in 0..4 {
            let line = format!("{i}").repeat(90);
            let bytes = format!(
                "\x1b]133;A\x07$ \x1b]133;B\x07c{i}\r\n\x1b]133;C\x07{line}\r\n\x1b]133;D;0\x07"
            );
            tracker.feed_at(&mut emu, bytes.as_bytes(), t0);
        }
        tracker.resize(&mut emu, 20, 4, &[]).expect("mudou");
        let rows = emu.searchable_rows();
        let mut on_grid = 0;
        for (i, b) in tracker.blocks().iter().enumerate() {
            assert_eq!(b.output, format!("{i}").repeat(90));
            if let Some(line) = b.prompt_start_line {
                on_grid += 1;
                assert_eq!(rows[line as usize].1, format!("$ c{i}"));
            }
        }
        assert!((1..4).contains(&on_grid), "{on_grid}");
    }
}
