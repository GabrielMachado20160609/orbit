pub mod archive;
pub mod blocks;
pub mod emulator;
pub mod input;
pub mod palette;
pub mod search;

pub use alacritty_terminal::grid::Scroll;
pub use alacritty_terminal::index::{Column, Line, Point, Side};
pub use alacritty_terminal::selection::SelectionType;
pub use alacritty_terminal::term::cell::Flags as CellFlags;
pub use alacritty_terminal::term::{
    point_to_viewport, RenderableContent, RenderableCursor, TermMode,
};
pub use alacritty_terminal::vte::ansi::{Color as AnsiColor, CursorShape, NamedColor, Rgb};

pub use archive::{CompactReport, ScrollbackArchive};
pub use blocks::{
    block_visual_span, sticky_header_block, BlockFeedResult, BlockTracker, CommandProgress,
};
pub use emulator::{GridSize, TermEvent, TerminalEmulator, TerminalHyperlink};
pub use input::{
    encode_key, encode_mouse_wheel_alt_scroll, encode_mouse_wheel_report, encode_paste,
    is_unsafe_paste_char, sanitize_paste, TermKey, TermModifiers,
};
pub use orbit_pty::ProgressState;
pub use palette::{
    resolve_cell_colors, resolve_color, resolve_index, TerminalPalette, DEFAULT_BG, DEFAULT_CURSOR,
    DEFAULT_FG, LIGHT_BG, LIGHT_CURSOR, LIGHT_FG, LIGHT_SELECTION_BG, SELECTION_BG,
};
pub use search::{search_rows, SearchHit, SearchIndex, SearchOptions};
