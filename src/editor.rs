use anyhow::Result;
use crossterm::{
    cursor,
    event::{
        self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
        MouseEventKind,
    },
    queue,
    style::{
        Attribute, Color, Print, ResetColor, SetAttribute, SetBackgroundColor, SetForegroundColor,
    },
    terminal::{BeginSynchronizedUpdate, Clear, ClearType, EndSynchronizedUpdate},
};
use std::io::{Write, stdout};
use std::time::{Duration, Instant};

use crate::buffer::{
    Buffer, Position, Selection, char_display_width, sanitize_render_char, str_display_width,
};
use crate::clipboard::ClipboardManager;
use crate::config::{Action, Config};
use crate::highlighter::{CellStyle, Highlighter, RowRenderContext};
use crate::terminal::Terminal;

fn truncate_to_display_width(s: &str, max_cols: usize) -> (String, usize) {
    let mut out = String::new();
    let mut width = 0;
    for c in s.chars() {
        let safe = sanitize_render_char(c);
        let w = char_display_width(safe);
        if width + w > max_cols {
            break;
        }
        out.push(safe);
        width += w;
    }
    (out, width)
}

fn tail_to_display_width(s: &str, max_cols: usize) -> (String, usize) {
    let chars: Vec<char> = s.chars().map(sanitize_render_char).collect();
    let mut width = 0;
    let mut start_idx = chars.len();
    for (idx, &c) in chars.iter().enumerate().rev() {
        let w = char_display_width(c);
        if width + w > max_cols {
            break;
        }
        width += w;
        start_idx = idx;
    }
    (chars[start_idx..].iter().collect(), width)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptState {
    None,
    SaveAs {
        input: String,
    },
    ConfirmSudoSave {
        path: String,
    },
    Search {
        query: String,
        saved_cx: usize,
        saved_cy: usize,
        case_sensitive: bool,
    },
    GotoLine {
        input: String,
    },
}

fn matching_closing_delimiter(c: char) -> Option<char> {
    match c {
        '(' => Some(')'),
        '{' => Some('}'),
        '[' => Some(']'),
        '<' => Some('>'),
        '"' => Some('"'),
        '\'' => Some('\''),
        '`' => Some('`'),
        _ => None,
    }
}

fn is_closing_delimiter(c: char) -> bool {
    matches!(c, ')' | '}' | ']' | '>' | '"' | '\'' | '`')
}

fn is_matching_empty_pair(left: char, right: char) -> bool {
    matches!(
        (left, right),
        ('(', ')') | ('{', '}') | ('[', ']') | ('<', '>') | ('"', '"') | ('\'', '\'') | ('`', '`')
    )
}

fn is_printable_text_input(c: char, modifiers: KeyModifiers) -> bool {
    if !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) {
        return true;
    }
    // Windows / WSL AltGr sends CONTROL | ALT alongside the composed symbol or non-ASCII character
    modifiers.contains(KeyModifiers::CONTROL | KeyModifiers::ALT)
        && !c.is_ascii_alphabetic()
        && !c.is_control()
}

fn to_title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut new_word = true;
    for c in s.chars() {
        if c.is_alphanumeric() {
            if new_word {
                for u in c.to_uppercase() {
                    out.push(u);
                }
                new_word = false;
            } else {
                for l in c.to_lowercase() {
                    out.push(l);
                }
            }
        } else {
            new_word = c != '\'' && c != '’';
            out.push(c);
        }
    }
    out
}

fn adapt_box_for_console(lines: Vec<String>) -> Vec<String> {
    if !crate::highlighter::is_linux_console() {
        return lines;
    }
    lines
        .into_iter()
        .map(|l| {
            l.replace('╭', "┌")
                .replace('╮', "┐")
                .replace('╰', "└")
                .replace('╯', "┘")
                .replace('◯', " ")
        })
        .collect()
}

fn cycle_text_case(s: &str) -> String {
    let lower = s.to_lowercase();
    let upper = s.to_uppercase();
    let title = to_title_case(s);

    if s == upper {
        lower
    } else if s == lower {
        if title != lower { title } else { upper }
    } else {
        upper
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorCommand {
    Action(Action),
    Move { code: KeyCode, select: bool },
    MoveWord { forward: bool, select: bool },
    InsertChar(char),
    InsertNewline,
    Backspace,
    Delete,
    InsertTab,
    Noop,
}

const DOUBLE_CLICK_MS: u128 = 450;
const MOUSE_SCROLL_LINES: usize = 3;
const MOUSE_H_SCROLL_COLS: usize = 6;

pub struct Editor {
    should_quit: bool,
    buffer: Buffer,
    pub config: Config,
    pub selection: Option<Selection>,
    pub clipboard: ClipboardManager,
    pub highlighter: Highlighter,
    pub show_welcome: bool,
    pub show_help: bool,
    pub soft_wrap: bool,
    last_click: Option<(Instant, Position, u8)>,
    pub viewport_scrolled_by_mouse: bool,
    cx: usize,
    cy: usize,
    rx: usize,
    desired_cx: usize,
    row_offset: usize,
    col_offset: usize,
    quit_confirm_pending: bool,
    pub status_message: Option<String>,
    pub prompt: PromptState,
    pub last_search_query: String,
    pub last_search_case_sensitive: bool,
}

impl Editor {
    #[allow(dead_code)]
    pub fn new(buffer: Buffer) -> Self {
        Self::with_config(buffer, Config::default())
    }

    pub fn with_config(mut buffer: Buffer, mut config: Config) -> Self {
        let (tab_width, _) = config.resolve_filetype_settings(buffer.filename.as_deref());
        buffer.set_tab_width(tab_width);
        let highlighter =
            Highlighter::with_background(&config.syntax_theme, config.theme.background);
        config.theme = config
            .theme
            .resolve_with_contrast(highlighter.is_light(), highlighter.is_contrast());
        let show_welcome = config.show_welcome && buffer.is_empty() && buffer.filename.is_none();
        let soft_wrap = config.resolve_soft_wrap(buffer.filename.as_deref());
        let status_message = if buffer.read_only {
            let name = buffer.filename.as_deref().unwrap_or("[No Name]");
            Some(format!(
                "WARNING: '{name}' is read-only (saving will require sudo)."
            ))
        } else {
            None
        };
        Self {
            should_quit: false,
            buffer,
            config,
            selection: None,
            clipboard: ClipboardManager::new(),
            highlighter,
            show_welcome,
            show_help: false,
            soft_wrap,
            last_click: None,
            viewport_scrolled_by_mouse: false,
            cx: 0,
            cy: 0,
            rx: 0,
            desired_cx: 0,
            row_offset: 0,
            col_offset: 0,
            quit_confirm_pending: false,
            status_message,
            prompt: PromptState::None,
            last_search_query: String::new(),
            last_search_case_sensitive: false,
        }
    }

    /// Returns the detected syntax name for the active buffer.
    pub fn detected_syntax_name(&self) -> String {
        let first_line = self.buffer.get_row(0).map(|r| r.text());
        self.highlighter
            .detect_syntax_name(self.buffer.filename.as_deref(), first_line.as_deref())
    }

    /// Returns the active non-empty selection, if any.
    pub fn active_selection(&self) -> Option<Selection> {
        self.selection.filter(|s| !s.is_empty())
    }

    /// The main event loop.
    pub fn run(&mut self) -> Result<()> {
        loop {
            self.refresh_screen()?;

            if self.should_quit {
                break;
            }

            self.process_keypress()?;
        }
        Ok(())
    }

    /// Returns the character length of the row currently under the cursor.
    fn current_row_len(&self) -> usize {
        self.buffer.get_row(self.cy).map_or(0, |row| row.len)
    }

    /// Computes the visual render column `rx` corresponding to `(self.cx, self.cy)`
    /// after expanding `\t` characters to configured tab stops.
    pub fn visual_cx(&self) -> usize {
        self.buffer
            .get_row(self.cy)
            .map_or(self.cx, |row| row.cx_to_rx(self.cx))
    }

    /// Computes the dynamic width of the line-number gutter (`digits + 4` for `" N │ "`).
    pub fn gutter_width(&self) -> usize {
        self.buffer.len().max(1).to_string().len() + 4
    }

    /// Formats a 1-based line number right-aligned within the dynamic gutter width with a ` │ ` separator.
    pub fn format_gutter_line(&self, file_row: usize) -> String {
        let digits = self.buffer.len().max(1).to_string().len();
        format!(" {:>width$} │ ", file_row + 1, width = digits)
    }

    /// Formats a blank continuation gutter cell (`"    │ "`) for soft-wrapped line segments.
    pub fn format_continuation_gutter(&self) -> String {
        let digits = self.buffer.len().max(1).to_string().len();
        format!(" {:>width$} │ ", "", width = digits)
    }

    /// Returns the visual `(start_rx, end_rx)` segments for soft-wrapping `file_row` across
    /// `text_cols` columns, including an extra empty cursor segment when `file_row == self.cy`
    /// and the cursor sits at the exact right edge of a full wrapped segment.
    pub fn row_wrap_segments(&self, file_row: usize, text_cols: usize) -> Vec<(usize, usize)> {
        let wrap_cols = text_cols.max(1);
        let Some(row) = self.buffer.get_row(file_row) else {
            return vec![(0, 0)];
        };
        let mut segs = row.wrap_segments(wrap_cols);
        if file_row == self.cy {
            let rx = self.visual_cx();
            if let Some(&(last_start, last_end)) = segs.last()
                && rx >= last_end
                && last_end.saturating_sub(last_start) >= wrap_cols
            {
                segs.push((last_end, last_end));
            }
        }
        segs
    }

    fn cursor_wrap_segment_and_col(&self, wrap_cols: usize) -> (usize, usize) {
        let rx = self.visual_cx();
        let segs = self.row_wrap_segments(self.cy, wrap_cols);
        for (idx, &(start_rx, end_rx)) in segs.iter().enumerate() {
            if rx >= start_rx && (rx < end_rx || idx + 1 == segs.len()) {
                return (idx, rx.saturating_sub(start_rx));
            }
        }
        (0, 0)
    }

    /// Returns the number of visual screen rows required to display buffer row `file_row`
    /// across `text_cols` columns when `self.soft_wrap` is active.
    pub fn wrapped_row_height(&self, file_row: usize, text_cols: usize) -> usize {
        if !self.soft_wrap {
            return 1;
        }
        self.row_wrap_segments(file_row, text_cols).len()
    }

    /// Returns the 0-based terminal screen row where the text viewport begins.
    pub fn first_text_screen_row(&self) -> u16 {
        u16::from(self.config.show_tab_line)
    }

    /// Returns `true` when an interactive prompt is currently active in the bottom prompt bar.
    pub fn has_prompt_bar(&self) -> bool {
        !matches!(self.prompt, PromptState::None)
    }

    /// Computes the text viewport dimensions `(text_cols, text_rows)` after reserving the gutter,
    /// the top tab bar (when enabled), the status bar row, and the dedicated bottom prompt/message bar.
    pub fn text_viewport(&self, cols: u16, rows: u16) -> (usize, usize) {
        let text_cols = (cols as usize).saturating_sub(self.gutter_width());
        let reserved_rows = usize::from(self.config.show_tab_line) + 2;
        let text_rows = (rows as usize).saturating_sub(reserved_rows);
        (text_cols, text_rows)
    }

    /// Formats the top tab line string padded to `cols` terminal columns.
    #[allow(dead_code)]
    pub fn format_tab_line(&self, cols: usize) -> String {
        if cols == 0 {
            return String::new();
        }
        let name = self.buffer.filename.as_deref().unwrap_or("[No Name]");
        let dirty = if self.buffer.dirty { "[*]" } else { "" };
        let label = format!(" {name}{dirty} │");
        let (clean_label, label_w) = truncate_to_display_width(&label, cols);
        let padding = " ".repeat(cols.saturating_sub(label_w));
        format!("{clean_label}{padding}")
    }

    /// Formats the centered Quick Start welcome popup box lines.
    pub fn format_welcome_box(&self) -> Vec<String> {
        let version = env!("CARGO_PKG_VERSION");
        let title = format!("omo v{version} — One Mode Only");
        let rows = [
            "╭────╮ ╭──╮ ╭──╮ ╭────╮",
            "│ ◯  ├─┤  ╰─╯  ├─┤ ◯  │",
            "╰────┴─╯       ╰─┴────╯",
            "",
            title.as_str(),
            "Unimodal Terminal Text Editor",
            "",
            "Quick Start:",
            "  Type       : Insert Text Immediately",
            "  Ctrl + S   : Save File",
            "  Ctrl + Q   : Quit Editor",
            "  Ctrl + F   : Find in File",
            "  Ctrl + G   : Go to Line",
            "  Ctrl + Z/Y : Undo / Redo",
            "  F1 / Alt+H : Open / Close Help Overlay",
        ];
        let max_line_w = rows.iter().map(|l| str_display_width(l)).max().unwrap_or(0);
        let inner_w = (max_line_w + 2).max(38);
        let mut out = Vec::with_capacity(rows.len() + 2);
        out.push(format!("╭{}╮", "─".repeat(inner_w + 2)));
        for (idx, line) in rows.iter().enumerate() {
            let line_w = str_display_width(line);
            if idx <= 5 {
                let left_pad = inner_w.saturating_sub(line_w) / 2;
                let right_pad = inner_w.saturating_sub(line_w + left_pad);
                out.push(format!(
                    "│ {}{}{} │",
                    " ".repeat(left_pad),
                    line,
                    " ".repeat(right_pad)
                ));
            } else {
                let right_pad = inner_w.saturating_sub(line_w);
                out.push(format!("│ {}{} │", line, " ".repeat(right_pad)));
            }
        }
        out.push(format!("╰{}╯", "─".repeat(inner_w + 2)));
        adapt_box_for_console(out)
    }

    /// Formats the centered keybinding help overlay box lines (`F1` / `Alt+H`).
    pub fn format_help_box(&self) -> Vec<String> {
        let rows = [
            "omo Keybinding Reference",
            "",
            "File & Session:",
            "  Ctrl+S / F2           : Save File",
            "  Ctrl+Q                : Quit (Twice if Dirty)",
            "  F1 / Alt+H / Esc      : Open / Close Help Overlay",
            "",
            "Editing & Clipboard:",
            "  Ctrl+Z / Ctrl+Y       : Undo / Redo",
            "  Ctrl+C / Ctrl+X       : Copy / Cut",
            "  Ctrl+V / Ctrl+A       : Paste / Select All",
            "  Ctrl+U / Alt+U        : Cycle Selection Case",
            "  Ctrl+D / Ctrl+Shift+D : Duplicate / Delete Line",
            "  Alt+Up / Alt+Down     : Move Line(s) Up / Down",
            "  Tab / Shift+Tab       : Indent / Unindent",
            "  Alt+W                 : Toggle Soft Wrap",
            "",
            "Navigation & Search:",
            "  Ctrl+F / F3           : Incremental Search",
            "  Ctrl+U / Ctrl+Bksp    : Clear Search Query",
            "  Ctrl+G                : Go to Line",
            "  Home / End / PgUp/Dn  : Line / Page Navigation",
            "  Ctrl+Left / Right     : Jump by Word",
            "  Shift + Arrows        : Select Text",
        ];
        let max_line_w = rows.iter().map(|l| str_display_width(l)).max().unwrap_or(0);
        let raw_w = max_line_w + 2;
        let inner_w = if raw_w % 2 == 1 { raw_w + 1 } else { raw_w };
        let mut out = Vec::with_capacity(rows.len() + 2);
        out.push(format!("╭{}╮", "─".repeat(inner_w + 2)));
        for (idx, line) in rows.iter().enumerate() {
            let line_w = str_display_width(line);
            if idx == 0 {
                let left_pad = inner_w.saturating_sub(line_w) / 2;
                let right_pad = inner_w.saturating_sub(line_w + left_pad);
                out.push(format!(
                    "│ {}{}{} │",
                    " ".repeat(left_pad),
                    line,
                    " ".repeat(right_pad)
                ));
            } else {
                let right_pad = inner_w.saturating_sub(line_w);
                out.push(format!("│ {}{} │", line, " ".repeat(right_pad)));
            }
        }
        out.push(format!("╰{}╯", "─".repeat(inner_w + 2)));
        adapt_box_for_console(out)
    }

    /// Returns `true` if the active cursor should be shown on screen for a viewport of `text_rows` lines.
    /// When the user has scrolled the viewport away from `self.cy` with the mouse wheel (and no
    /// bottom prompt bar is active), the hardware cursor is hidden until the cursor re-enters view.
    pub fn is_cursor_visible(&self, text_rows: usize) -> bool {
        if self.has_prompt_bar() {
            return true;
        }
        let rows_bound = text_rows.max(1);
        self.cy >= self.row_offset && self.cy < self.row_offset + rows_bound
    }

    /// Translates terminal screen coordinates `(screen_col, screen_row)` into buffer coordinates
    /// `Position { row, col }`, returning `None` if the click occurred outside the text viewport.
    /// Coordinates inside the line-number gutter (`screen_col < gutter_width`) clamp to column `0`.
    #[allow(dead_code)]
    pub fn screen_to_buffer_pos(
        &self,
        screen_col: u16,
        screen_row: u16,
        total_rows: u16,
    ) -> Option<Position> {
        self.screen_to_buffer_pos_with_cols(screen_col, screen_row, 80, total_rows)
    }

    pub fn screen_to_buffer_pos_with_cols(
        &self,
        screen_col: u16,
        screen_row: u16,
        total_cols: u16,
        total_rows: u16,
    ) -> Option<Position> {
        let top = self.first_text_screen_row();
        let (text_cols, text_rows) = self.text_viewport(total_cols, total_rows);
        if screen_row < top || (screen_row - top) as usize >= text_rows {
            return None;
        }
        if self.buffer.is_empty() {
            return Some(Position::new(0, 0));
        }

        let rel_row = (screen_row - top) as usize;
        let gutter_w = self.gutter_width();

        if self.soft_wrap {
            let wrap_cols = text_cols.max(1);
            let mut cur_vis = 0usize;
            let mut file_row = self.row_offset.min(self.buffer.len() - 1);
            let mut seg = 0usize;
            while file_row < self.buffer.len() {
                let h = self.wrapped_row_height(file_row, wrap_cols);
                if rel_row < cur_vis + h {
                    seg = rel_row - cur_vis;
                    break;
                }
                cur_vis += h;
                if file_row + 1 >= self.buffer.len() {
                    seg = h.saturating_sub(1);
                    break;
                }
                file_row += 1;
            }
            let segs = self.row_wrap_segments(file_row, wrap_cols);
            let (seg_start, seg_end) = segs.get(seg).copied().unwrap_or((0, 0));
            let cx = if (screen_col as usize) < gutter_w {
                self.buffer
                    .get_row(file_row)
                    .map_or(0, |row| row.rx_to_cx(seg_start))
            } else {
                let target_rx = (seg_start + (screen_col as usize - gutter_w)).min(seg_end);
                self.buffer
                    .get_row(file_row)
                    .map_or(0, |row| row.rx_to_cx(target_rx))
            };
            return Some(Position::new(file_row, cx));
        }

        let file_row = (self.row_offset + rel_row).min(self.buffer.len() - 1);
        let cx = if (screen_col as usize) < gutter_w {
            0
        } else {
            let target_rx = self.col_offset + (screen_col as usize - gutter_w);
            self.buffer
                .get_row(file_row)
                .map_or(0, |row| row.rx_to_cx(target_rx))
        };
        Some(Position::new(file_row, cx))
    }

    /// Computes the hardware cursor screen coordinates `(screen_cx, screen_cy)` using visual tab-expanded `rx`.
    pub fn cursor_screen_position(&self) -> (u16, u16) {
        let rx = self.visual_cx();
        let screen_cx = (self.gutter_width() + rx.saturating_sub(self.col_offset))
            .min(u16::MAX as usize) as u16;
        let screen_cy = (self.first_text_screen_row() as usize
            + self.cy.saturating_sub(self.row_offset))
        .min(u16::MAX as usize) as u16;
        (screen_cx, screen_cy)
    }

    /// Computes the active hardware cursor screen coordinates, placing the cursor on the bottom
    /// prompt bar (below the status bar) when an interactive prompt is active and clamping to terminal bounds.
    pub fn active_cursor_screen_position(&self, cols: u16, rows: u16) -> (u16, u16) {
        let max_col = cols.saturating_sub(1);
        let max_row = rows.saturating_sub(1);
        match &self.prompt {
            PromptState::SaveAs { input } => {
                let prompt_prefix = format!(" Save as: {input}");
                let width = str_display_width(&prompt_prefix).min(u16::MAX as usize) as u16;
                return (width.min(max_col), max_row);
            }
            PromptState::ConfirmSudoSave { .. } => {
                let prompt_prefix = " Permission denied. Save with sudo? (y/n): ";
                let width = str_display_width(prompt_prefix).min(u16::MAX as usize) as u16;
                return (width.min(max_col), max_row);
            }
            PromptState::Search {
                query,
                case_sensitive,
                ..
            } => {
                let mode = if *case_sensitive { "Aa" } else { "aa" };
                let prompt_prefix = format!(" Search [{mode}]: {query}");
                let width = str_display_width(&prompt_prefix).min(u16::MAX as usize) as u16;
                return (width.min(max_col), max_row);
            }
            PromptState::GotoLine { input } => {
                let prompt_prefix = format!(" Go to line: {input}");
                let width = str_display_width(&prompt_prefix).min(u16::MAX as usize) as u16;
                return (width.min(max_col), max_row);
            }
            PromptState::None => {}
        }
        let (screen_cx, screen_cy) = if self.soft_wrap {
            let wrap_cols = (cols as usize).saturating_sub(self.gutter_width()).max(1);
            let mut visual_y = self.first_text_screen_row() as usize;
            for r in self.row_offset..self.cy {
                visual_y += self.wrapped_row_height(r, wrap_cols);
            }
            let (seg_idx, col_in_seg) = self.cursor_wrap_segment_and_col(wrap_cols);
            visual_y += seg_idx;
            let visual_x = self.gutter_width() + col_in_seg;
            (
                visual_x.min(u16::MAX as usize) as u16,
                visual_y.min(u16::MAX as usize) as u16,
            )
        } else {
            self.cursor_screen_position()
        };
        let max_text_row = rows.saturating_sub(3);
        (screen_cx.min(max_col), screen_cy.min(max_text_row))
    }

    /// Formats the status bar string padded to `cols` terminal columns.
    pub fn format_status_bar(&self, cols: usize) -> String {
        if cols == 0 {
            return String::new();
        }

        let name = self.buffer.filename.as_deref().unwrap_or("[No Name]");
        let dirty = if self.buffer.dirty { "[+]" } else { "" };
        let syntax = self.detected_syntax_name();
        let left = format!(" {name}{dirty} │ {syntax}");

        let eol = if self.buffer.crlf { "CRLF" } else { "LF" };
        let right = format!(
            "{eol} │ Ln {}, Col {} │ {} lines ",
            self.cy + 1,
            self.cx + 1,
            self.buffer.len()
        );

        let (clean_left, left_len) = truncate_to_display_width(&left, usize::MAX);
        let (clean_right, right_len) = truncate_to_display_width(&right, usize::MAX);

        if left_len + right_len <= cols {
            let padding = " ".repeat(cols - left_len - right_len);
            format!("{clean_left}{padding}{clean_right}")
        } else if right_len < cols {
            let keep_left = cols - right_len;
            let (truncated_left, trunc_w) = truncate_to_display_width(&clean_left, keep_left);
            let padding = " ".repeat(keep_left - trunc_w);
            format!("{truncated_left}{padding}{clean_right}")
        } else {
            let (truncated_right, trunc_w) = truncate_to_display_width(&clean_right, cols);
            let padding = " ".repeat(cols - trunc_w);
            format!("{truncated_right}{padding}")
        }
    }

    /// Formats the bottom prompt/message bar displayed on the line below the status bar.
    pub fn format_prompt_bar(&self, cols: usize) -> String {
        if cols == 0 {
            return String::new();
        }

        if matches!(self.prompt, PromptState::None) {
            let Some(msg) = &self.status_message else {
                return " ".repeat(cols);
            };
            let raw = format!(" {msg}");
            let (truncated, width) = truncate_to_display_width(&raw, cols);
            let padding = " ".repeat(cols - width);
            return format!("{truncated}{padding}");
        }

        let raw = match &self.prompt {
            PromptState::SaveAs { input } => format!(" Save as: {input}"),
            PromptState::ConfirmSudoSave { .. } => {
                " Permission denied. Save with sudo? (y/n): ".to_string()
            }
            PromptState::Search {
                query,
                case_sensitive,
                ..
            } => {
                let mode = if *case_sensitive { "Aa" } else { "aa" };
                format!(" Search [{mode}]: {query}")
            }
            PromptState::GotoLine { input } => format!(" Go to line: {input}"),
            PromptState::None => unreachable!(),
        };

        let (clean, width) = truncate_to_display_width(&raw, usize::MAX);
        if width <= cols {
            let padding = " ".repeat(cols - width);
            format!("{clean}{padding}")
        } else {
            let (tail, tail_w) = tail_to_display_width(&clean, cols);
            let padding = " ".repeat(cols - tail_w);
            format!("{tail}{padding}")
        }
    }

    /// Adjusts vertical and horizontal viewport offsets so the cursor stays visible.
    pub fn scroll(&mut self, screen_cols: usize, screen_rows: usize) {
        self.rx = self.visual_cx();

        if self.cy < self.row_offset {
            self.row_offset = self.cy;
        }

        if self.soft_wrap {
            self.col_offset = 0;
            let wrap_cols = screen_cols.max(1);
            if screen_rows > 0 {
                let (cur_seg, _) = self.cursor_wrap_segment_and_col(wrap_cols);
                while self.row_offset < self.cy {
                    let mut used_rows = 0usize;
                    for r in self.row_offset..self.cy {
                        used_rows += self.wrapped_row_height(r, wrap_cols);
                    }
                    used_rows += cur_seg + 1;
                    if used_rows <= screen_rows {
                        break;
                    }
                    self.row_offset += 1;
                }
            }
            return;
        }

        if screen_rows > 0 && self.cy >= self.row_offset + screen_rows {
            self.row_offset = self.cy - screen_rows + 1;
        }

        if self.rx < self.col_offset {
            self.col_offset = self.rx;
        }
        if screen_cols > 0 && self.rx >= self.col_offset + screen_cols {
            self.col_offset = self.rx - screen_cols + 1;
        }
    }

    /// Moves the cursor according to a navigation key and terminal viewport height.
    pub fn move_cursor(&mut self, code: KeyCode, viewport_rows: usize) {
        self.buffer.break_undo_coalesce();
        match code {
            KeyCode::Up if self.cy > 0 => {
                self.cy -= 1;
                self.cx = self
                    .buffer
                    .get_row(self.cy)
                    .map_or(0, |row| row.rx_to_cx(self.desired_cx));
            }
            KeyCode::Down if self.cy + 1 < self.buffer.len() => {
                self.cy += 1;
                self.cx = self
                    .buffer
                    .get_row(self.cy)
                    .map_or(0, |row| row.rx_to_cx(self.desired_cx));
            }
            KeyCode::Left => {
                if self.cx > 0 {
                    self.cx -= 1;
                    self.desired_cx = self.visual_cx();
                } else if self.cy > 0 {
                    self.cy -= 1;
                    self.cx = self.current_row_len();
                    self.desired_cx = self.visual_cx();
                }
            }
            KeyCode::Right => {
                let row_len = self.current_row_len();
                if self.cx < row_len {
                    self.cx += 1;
                    self.desired_cx = self.visual_cx();
                } else if self.cy + 1 < self.buffer.len() {
                    self.cy += 1;
                    self.cx = 0;
                    self.desired_cx = 0;
                }
            }
            KeyCode::Home => {
                let first_non_ws = self
                    .buffer
                    .get_row(self.cy)
                    .map_or(0, |row| row.first_non_whitespace_cx());
                if self.cx == first_non_ws {
                    self.cx = 0;
                } else {
                    self.cx = first_non_ws;
                }
                self.desired_cx = self.visual_cx();
            }
            KeyCode::End => {
                self.cx = self.current_row_len();
                self.desired_cx = self.visual_cx();
            }
            KeyCode::PageUp => {
                if self.buffer.is_empty() || self.cy == 0 {
                    self.cy = 0;
                    self.cx = 0;
                    self.desired_cx = 0;
                    self.row_offset = 0;
                } else {
                    let step = viewport_rows.max(1);
                    self.cy = self.cy.saturating_sub(step);
                    self.row_offset = self.row_offset.saturating_sub(step);
                    if self.cy == 0 {
                        self.cx = 0;
                        self.desired_cx = 0;
                    } else {
                        self.cx = self
                            .buffer
                            .get_row(self.cy)
                            .map_or(0, |row| row.rx_to_cx(self.desired_cx));
                    }
                }
            }
            KeyCode::PageDown if !self.buffer.is_empty() => {
                let last_row = self.buffer.len() - 1;
                if self.cy >= last_row {
                    self.cy = last_row;
                    self.cx = self.current_row_len();
                    self.desired_cx = self.visual_cx();
                } else {
                    let step = viewport_rows.max(1);
                    self.cy = (self.cy + step).min(last_row);
                    self.row_offset = (self.row_offset + step).min(last_row);
                    if self.cy == last_row {
                        self.cx = self.current_row_len();
                        self.desired_cx = self.visual_cx();
                    } else {
                        self.cx = self
                            .buffer
                            .get_row(self.cy)
                            .map_or(0, |row| row.rx_to_cx(self.desired_cx));
                    }
                }
            }
            _ => {}
        }
    }

    /// Moves the cursor with optional selection extension (`Shift` held).
    pub fn move_cursor_with_selection(
        &mut self,
        code: KeyCode,
        viewport_rows: usize,
        select: bool,
    ) {
        if select {
            let anchor = self
                .selection
                .map_or(Position::new(self.cy, self.cx), |s| s.anchor);
            self.move_cursor(code, viewport_rows);
            let head = Position::new(self.cy, self.cx);
            self.selection = if anchor == head {
                None
            } else {
                Some(Selection::new(anchor, head))
            };
        } else {
            self.selection = None;
            self.move_cursor(code, viewport_rows);
        }
    }

    /// Moves the cursor by one word left or right with optional selection extension.
    pub fn move_word_with_selection(&mut self, forward: bool, select: bool) {
        if select {
            let anchor = self
                .selection
                .map_or(Position::new(self.cy, self.cx), |s| s.anchor);
            if forward {
                self.trigger_word_right_raw();
            } else {
                self.trigger_word_left_raw();
            }
            let head = Position::new(self.cy, self.cx);
            self.selection = if anchor == head {
                None
            } else {
                Some(Selection::new(anchor, head))
            };
        } else {
            self.selection = None;
            if forward {
                self.trigger_word_right_raw();
            } else {
                self.trigger_word_left_raw();
            }
        }
    }

    /// Inserts a single character at the cursor position and advances `cx`.
    /// When `auto_pairs` is enabled for the active buffer, handles closing-delimiter skip-over
    /// and auto-inserts matching closing brackets/quotes with context awareness.
    pub fn insert_char(&mut self, c: char) {
        if let Some(sel) = self.active_selection() {
            let (start, end) = sel.ordered();
            self.buffer.record_snapshot(self.cx, self.cy);
            let pos = self.buffer.delete_range_no_snapshot(start, end);
            self.selection = None;
            self.cx = pos.col;
            self.cy = pos.row;
            self.buffer.insert_char_no_snapshot(self.cx, self.cy, c);
            self.cx += 1;
            self.desired_cx = self.visual_cx();
            return;
        }

        let auto_pairs = self
            .config
            .resolve_auto_pairs(self.buffer.filename.as_deref());
        if auto_pairs && c != '\t' {
            let next_ch = self
                .buffer
                .get_row(self.cy)
                .and_then(|r| r.char_at(self.cx));
            let prev_ch = if self.cx > 0 {
                self.buffer
                    .get_row(self.cy)
                    .and_then(|r| r.char_at(self.cx - 1))
            } else {
                None
            };

            // Closing delimiter skip-over (overtype) when the exact closing delimiter is already under cursor
            let suppress_gt_skip_for_arrow = c == '>' && matches!(prev_ch, Some('-' | '='));
            if is_closing_delimiter(c) && next_ch == Some(c) && !suppress_gt_skip_for_arrow {
                self.buffer.break_undo_coalesce();
                self.cx += 1;
                self.desired_cx = self.visual_cx();
                return;
            }

            if let Some(close_ch) = matching_closing_delimiter(c) {
                let suppress_for_quote_after_word = matches!(c, '\'' | '`')
                    && prev_ch.is_some_and(|p| p.is_alphanumeric() || p == '_');
                let suppress_before_word = next_ch.is_some_and(|n| n.is_alphanumeric() || n == '_');
                let first_non_ws = self
                    .buffer
                    .get_row(self.cy)
                    .map_or(0, |r| r.first_non_whitespace_cx());
                let suppress_for_angle_operator = c == '<'
                    && (prev_ch == Some('<')
                        || (prev_ch.is_some_and(char::is_whitespace) && self.cx > first_non_ws));

                if !suppress_for_quote_after_word
                    && !suppress_before_word
                    && !suppress_for_angle_operator
                {
                    self.buffer.insert_char(self.cx, self.cy, c);
                    self.buffer
                        .insert_char_no_snapshot(self.cx + 1, self.cy, close_ch);
                    self.cx += 1;
                    self.desired_cx = self.visual_cx();
                    return;
                }
            }
        }

        self.buffer.insert_char(self.cx, self.cy, c);
        self.cx += 1;
        self.desired_cx = self.visual_cx();
    }

    /// Inserts either soft-tab spaces up to the next tab stop (when `expand_tabs` is `true`
    /// for the active file type) or a literal `'\t'` character (when `expand_tabs` is `false`).
    /// When a selection is active, indents all lines covered by the selection by one tab stop.
    pub fn insert_tab(&mut self) {
        if let Some(sel) = self.active_selection() {
            let (start_row, end_row) = sel.line_range();
            let (tab_width, expand_tabs) = self
                .config
                .resolve_filetype_settings(self.buffer.filename.as_deref());
            self.cx = self.buffer.indent_lines(
                start_row,
                end_row,
                tab_width,
                expand_tabs,
                self.cx,
                self.cy,
            );
            let end_col = self.buffer.get_row(end_row).map_or(0, |r| r.len);
            self.selection = Some(Selection::new(
                Position::new(start_row, 0),
                Position::new(end_row, end_col),
            ));
            self.desired_cx = self.visual_cx();
            return;
        }

        let (tab_width, expand_tabs) = self
            .config
            .resolve_filetype_settings(self.buffer.filename.as_deref());
        if expand_tabs {
            let step = tab_width.max(1);
            let spaces = step - (self.visual_cx() % step);
            self.buffer.break_undo_coalesce();
            self.buffer.record_snapshot(self.cx, self.cy);
            for _ in 0..spaces {
                self.buffer.insert_char_no_snapshot(self.cx, self.cy, ' ');
                self.cx += 1;
            }
            self.desired_cx = self.visual_cx();
        } else {
            self.insert_char('\t');
        }
    }

    /// Splits the current line at the cursor (preserving indentation when `auto_indent` is enabled)
    /// and moves to the new line. Replaces any active selection first.
    pub fn insert_newline(&mut self) {
        if let Some(sel) = self.active_selection() {
            let (start, end) = sel.ordered();
            self.buffer.record_snapshot(self.cx, self.cy);
            let pos = self.buffer.delete_range_no_snapshot(start, end);
            self.selection = None;
            let (new_cx, new_cy) = self.buffer.insert_str_no_snapshot(pos.col, pos.row, "\n");
            self.cx = new_cx;
            self.cy = new_cy;
            self.desired_cx = self.visual_cx();
            return;
        }

        let (tab_width, expand_tabs) = self
            .config
            .resolve_filetype_settings(self.buffer.filename.as_deref());
        let (new_cx, new_cy) = self.buffer.insert_newline_smart(
            self.cx,
            self.cy,
            self.config.auto_indent,
            tab_width,
            expand_tabs,
        );
        self.cx = new_cx;
        self.cy = new_cy;
        self.desired_cx = self.visual_cx();
    }

    /// Deletes the character to the left of the cursor (or the active selection) or joins with the previous line.
    /// When `auto_pairs` is enabled and the cursor sits inside an empty delimiter pair `(|)`,
    /// deletes both delimiters in a single undo step.
    pub fn backspace(&mut self) {
        if let Some(sel) = self.active_selection() {
            let (start, end) = sel.ordered();
            let pos = self.buffer.delete_range(start, end, self.cx, self.cy);
            self.selection = None;
            self.cx = pos.col;
            self.cy = pos.row;
            self.desired_cx = self.visual_cx();
            return;
        }

        if self
            .config
            .resolve_auto_pairs(self.buffer.filename.as_deref())
            && self.cx > 0
            && let Some(row) = self.buffer.get_row(self.cy)
            && let (Some(left), Some(right)) = (row.char_at(self.cx - 1), row.char_at(self.cx))
            && is_matching_empty_pair(left, right)
        {
            self.buffer.record_snapshot(self.cx, self.cy);
            self.buffer.delete_forward_no_snapshot(self.cx, self.cy);
            if let Some((new_cx, new_cy)) = self.buffer.delete_char_no_snapshot(self.cx, self.cy) {
                self.cx = new_cx;
                self.cy = new_cy;
                self.desired_cx = self.visual_cx();
            }
            return;
        }

        let (tab_width, expand_tabs) = self
            .config
            .resolve_filetype_settings(self.buffer.filename.as_deref());
        if expand_tabs
            && self.cx > 1
            && let Some(row) = self.buffer.get_row(self.cy)
            && row.buffer.chars().take(self.cx).all(|c| c == ' ')
        {
            let step = tab_width.max(1);
            let remove_count = ((self.cx - 1) % step) + 1;
            if remove_count > 1 {
                self.buffer.record_snapshot(self.cx, self.cy);
                for _ in 0..remove_count {
                    if let Some((new_cx, new_cy)) =
                        self.buffer.delete_char_no_snapshot(self.cx, self.cy)
                    {
                        self.cx = new_cx;
                        self.cy = new_cy;
                    }
                }
                self.desired_cx = self.visual_cx();
                return;
            }
        }

        if let Some((new_cx, new_cy)) = self.buffer.delete_char(self.cx, self.cy) {
            self.cx = new_cx;
            self.cy = new_cy;
            self.desired_cx = self.visual_cx();
        }
    }

    /// Deletes the character under the cursor (or the active selection) or joins the next line.
    pub fn delete_forward(&mut self) {
        if let Some(sel) = self.active_selection() {
            let (start, end) = sel.ordered();
            let pos = self.buffer.delete_range(start, end, self.cx, self.cy);
            self.selection = None;
            self.cx = pos.col;
            self.cy = pos.row;
            self.desired_cx = self.visual_cx();
            return;
        }

        self.buffer.delete_forward(self.cx, self.cy);
        self.desired_cx = self.visual_cx();
    }

    fn handle_save_result(&mut self, path: &str, result: Result<usize>) -> bool {
        match result {
            Ok(bytes) => {
                let (tab_width, _) = self
                    .config
                    .resolve_filetype_settings(self.buffer.filename.as_deref());
                self.buffer.set_tab_width(tab_width);
                self.status_message = Some(format!("Wrote {bytes} bytes to {path}"));
                true
            }
            Err(err) => {
                let is_perm_denied = err
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied);
                if is_perm_denied {
                    self.prompt = PromptState::ConfirmSudoSave {
                        path: path.to_string(),
                    };
                    self.status_message = None;
                } else {
                    self.status_message = Some(format!("Save error: {err}"));
                }
                false
            }
        }
    }

    /// Saves the buffer or opens the inline Save-As prompt if the buffer is unnamed.
    /// Returns `true` if the buffer was saved immediately without error or prompt.
    pub fn trigger_save(&mut self) -> bool {
        if let Some(name) = self.buffer.filename.clone() {
            let res = self.buffer.save();
            self.handle_save_result(&name, res)
        } else {
            self.prompt = PromptState::SaveAs {
                input: String::new(),
            };
            self.status_message = None;
            false
        }
    }

    /// Handles a quit request, requiring a second consecutive Quit action when dirty.
    pub fn trigger_quit(&mut self) {
        if self.buffer.dirty && !self.quit_confirm_pending {
            self.quit_confirm_pending = true;
            self.status_message =
                Some("WARNING! Unsaved changes. Press Ctrl+Q again to quit.".to_string());
        } else {
            self.should_quit = true;
        }
    }

    /// Reverts the most recent buffer edit and restores its cursor coordinates.
    pub fn trigger_undo(&mut self) {
        self.selection = None;
        if let Some((cx, cy)) = self.buffer.undo(self.cx, self.cy) {
            self.cx = cx;
            self.cy = cy;
            self.desired_cx = self.visual_cx();
            self.status_message = Some("Undo.".to_string());
        } else {
            self.status_message = Some("Already at oldest change.".to_string());
        }
    }

    /// Reapplies the most recently undone buffer edit and restores its cursor coordinates.
    pub fn trigger_redo(&mut self) {
        self.selection = None;
        if let Some((cx, cy)) = self.buffer.redo(self.cx, self.cy) {
            self.cx = cx;
            self.cy = cy;
            self.desired_cx = self.visual_cx();
            self.status_message = Some("Redo.".to_string());
        } else {
            self.status_message = Some("Already at newest change.".to_string());
        }
    }

    /// Copies the active selection (or the current line when no selection is active) to the clipboard.
    pub fn trigger_copy(&mut self) {
        if let Some(sel) = self.active_selection() {
            let (start, end) = sel.ordered();
            let text = self.buffer.extract_range(start, end);
            let char_count = text.chars().count();
            self.clipboard.set_text(text);
            self.status_message = Some(format!("Copied {char_count} chars."));
        } else if let Some(row) = self.buffer.get_row(self.cy) {
            let text = format!("{}\n", row.text());
            self.clipboard.set_text(text);
            self.status_message = Some("Copied 1 line.".to_string());
        }
    }

    /// Cuts the active selection (or the current line when no selection is active) to the clipboard.
    pub fn trigger_cut(&mut self) {
        if let Some(sel) = self.active_selection() {
            let (start, end) = sel.ordered();
            let text = self.buffer.extract_range(start, end);
            let char_count = text.chars().count();
            self.clipboard.set_text(text);
            let pos = self.buffer.delete_range(start, end, self.cx, self.cy);
            self.selection = None;
            self.cx = pos.col;
            self.cy = pos.row;
            self.desired_cx = self.visual_cx();
            self.status_message = Some(format!("Cut {char_count} chars."));
        } else if let Some(row) = self.buffer.get_row(self.cy) {
            let text = format!("{}\n", row.text());
            self.clipboard.set_text(text);
            if let Some((_, new_cy)) = self.buffer.delete_line(self.cx, self.cy) {
                self.cy = new_cy;
                self.cx = self
                    .buffer
                    .get_row(self.cy)
                    .map_or(0, |r| r.rx_to_cx(self.desired_cx));
            }
            self.status_message = Some("Cut 1 line.".to_string());
        }
    }

    /// Pastes clipboard contents at the cursor (replacing any active selection) in a single undo step.
    pub fn trigger_paste(&mut self) {
        let text = self.clipboard.get_text();
        if text.is_empty() {
            return;
        }
        self.buffer.break_undo_coalesce();
        if let Some(sel) = self.active_selection() {
            let (start, end) = sel.ordered();
            self.buffer.record_snapshot(self.cx, self.cy);
            let pos = self.buffer.delete_range_no_snapshot(start, end);
            self.selection = None;
            let (new_cx, new_cy) = self.buffer.insert_str_no_snapshot(pos.col, pos.row, &text);
            self.cx = new_cx;
            self.cy = new_cy;
            self.desired_cx = self.visual_cx();
        } else {
            let (new_cx, new_cy) = self.buffer.insert_str(self.cx, self.cy, &text);
            self.cx = new_cx;
            self.cy = new_cy;
            self.desired_cx = self.visual_cx();
        }
    }

    /// Selects the entire buffer and places the cursor at the end of the document.
    pub fn trigger_select_all(&mut self) {
        if self.buffer.is_empty() {
            self.selection = None;
            return;
        }
        let last_row = self.buffer.len() - 1;
        let last_col = self.buffer.get_row(last_row).map_or(0, |r| r.len);
        let start = Position::new(0, 0);
        let end = Position::new(last_row, last_col);
        if start == end {
            self.selection = None;
        } else {
            self.selection = Some(Selection::new(start, end));
        }
        self.cy = last_row;
        self.cx = last_col;
        self.desired_cx = self.visual_cx();
    }

    /// Cycles the case of the active selection (`lowercase` -> `Title Case` -> `UPPERCASE` -> `lowercase`),
    /// preserving the active selection across the transformed text. Does nothing if no selection is active.
    pub fn trigger_cycle_case(&mut self) {
        let Some(sel) = self.active_selection() else {
            return;
        };
        let (start, end) = sel.ordered();
        let selected = self.buffer.extract_range(start, end);
        if !selected.chars().any(char::is_alphabetic) {
            return;
        }
        let transformed = cycle_text_case(&selected);
        if transformed == selected {
            return;
        }

        let head_was_at_start = sel.head < sel.anchor;
        self.buffer.break_undo_coalesce();
        self.buffer.record_snapshot(self.cx, self.cy);
        let pos = self.buffer.delete_range_no_snapshot(start, end);
        let (new_cx, new_cy) = self
            .buffer
            .insert_str_no_snapshot(pos.col, pos.row, &transformed);
        let new_end = Position::new(new_cy, new_cx);

        if head_was_at_start {
            self.selection = Some(Selection::new(new_end, pos));
            self.cx = pos.col;
            self.cy = pos.row;
        } else {
            self.selection = Some(Selection::new(pos, new_end));
            self.cx = new_end.col;
            self.cy = new_end.row;
        }
        self.desired_cx = self.visual_cx();
    }

    /// Duplicates the current line directly below and moves the cursor to the duplicated line.
    pub fn trigger_duplicate_line(&mut self) {
        self.selection = None;
        if let Some((new_cx, new_cy)) = self.buffer.duplicate_line(self.cx, self.cy) {
            self.cx = new_cx;
            self.cy = new_cy;
            self.desired_cx = self.visual_cx();
        }
    }

    /// Deletes the current line and clamps the cursor to the remaining buffer rows.
    pub fn trigger_delete_line(&mut self) {
        self.selection = None;
        if let Some((_, new_cy)) = self.buffer.delete_line(self.cx, self.cy) {
            self.cy = new_cy;
            self.cx = self
                .buffer
                .get_row(self.cy)
                .map_or(0, |row| row.rx_to_cx(self.desired_cx));
        }
    }

    /// Moves the current line (or selected line block) up by one row (`Alt+Up`).
    pub fn trigger_move_line_up(&mut self) {
        if let Some(sel) = self.active_selection() {
            let (start_row, end_row) = sel.line_range();
            if self
                .buffer
                .move_lines_up(start_row, end_row, self.cx, self.cy)
            {
                self.cy = self.cy.saturating_sub(1);
                let new_start = start_row - 1;
                let new_end = end_row - 1;
                let end_col = self.buffer.get_row(new_end).map_or(0, |r| r.len);
                self.selection = Some(Selection::new(
                    Position::new(new_start, 0),
                    Position::new(new_end, end_col),
                ));
                self.desired_cx = self.visual_cx();
            }
            return;
        }

        if let Some((new_cx, new_cy)) = self.buffer.move_line_up(self.cx, self.cy) {
            self.cx = new_cx;
            self.cy = new_cy;
            self.desired_cx = self.visual_cx();
        }
    }

    /// Moves the current line (or selected line block) down by one row (`Alt+Down`).
    pub fn trigger_move_line_down(&mut self) {
        if let Some(sel) = self.active_selection() {
            let (start_row, end_row) = sel.line_range();
            if self
                .buffer
                .move_lines_down(start_row, end_row, self.cx, self.cy)
            {
                self.cy = (self.cy + 1).min(self.buffer.len().saturating_sub(1));
                let new_start = start_row + 1;
                let new_end = end_row + 1;
                let end_col = self.buffer.get_row(new_end).map_or(0, |r| r.len);
                self.selection = Some(Selection::new(
                    Position::new(new_start, 0),
                    Position::new(new_end, end_col),
                ));
                self.desired_cx = self.visual_cx();
            }
            return;
        }

        if let Some((new_cx, new_cy)) = self.buffer.move_line_down(self.cx, self.cy) {
            self.cx = new_cx;
            self.cy = new_cy;
            self.desired_cx = self.visual_cx();
        }
    }

    /// Inserts a new line below the current row at the same indentation level without splitting
    /// the current line, and moves the cursor to the end of the new line's indentation.
    pub fn trigger_insert_line_below(&mut self) {
        self.selection = None;
        let (new_cx, new_cy) = self.buffer.insert_line_below(self.cx, self.cy);
        self.cx = new_cx;
        self.cy = new_cy;
        self.desired_cx = self.visual_cx();
    }

    /// Inserts a new line above the current row at the same indentation level without splitting
    /// the current line, and moves the cursor to the end of the new line's indentation.
    pub fn trigger_insert_line_above(&mut self) {
        self.selection = None;
        let (new_cx, new_cy) = self.buffer.insert_line_above(self.cx, self.cy);
        self.cx = new_cx;
        self.cy = new_cy;
        self.desired_cx = self.visual_cx();
    }

    /// Indents the active selection block (or inserts a tab at the cursor when no selection is active).
    pub fn trigger_indent(&mut self) {
        self.insert_tab();
    }

    /// Removes one tab stop of leading indentation from the active selection block or current line.
    pub fn trigger_unindent(&mut self) {
        if let Some(sel) = self.active_selection() {
            let (start_row, end_row) = sel.line_range();
            self.cx = self
                .buffer
                .unindent_lines(start_row, end_row, self.cx, self.cy);
            let end_col = self.buffer.get_row(end_row).map_or(0, |r| r.len);
            let new_sel =
                Selection::new(Position::new(start_row, 0), Position::new(end_row, end_col));
            self.selection = if new_sel.is_empty() {
                None
            } else {
                Some(new_sel)
            };
            self.desired_cx = self.visual_cx();
            return;
        }

        if let Some(new_cx) = self.buffer.unindent_line(self.cx, self.cy) {
            self.cx = new_cx;
            self.desired_cx = self.visual_cx();
        }
    }

    fn snap_viewport_to_cursor(&mut self, viewport_rows: usize) {
        self.viewport_scrolled_by_mouse = false;
        if self.cy < self.row_offset {
            self.row_offset = self.cy;
        }
        if viewport_rows > 0 && self.cy >= self.row_offset + viewport_rows {
            self.row_offset = self.cy - viewport_rows + 1;
        }
    }

    /// Handles a terminal bracketed paste event, normalizing line endings and inserting the
    /// payload in a single atomic undo snapshot without auto-indent or `auto_pairs`.
    pub fn handle_paste_event(&mut self, text: &str) {
        self.show_welcome = false;
        self.show_help = false;
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        if normalized.is_empty() {
            return;
        }

        match self.prompt.clone() {
            PromptState::SaveAs { mut input } => {
                let first_line = normalized.lines().next().unwrap_or("");
                input.push_str(first_line);
                self.prompt = PromptState::SaveAs { input };
                return;
            }
            PromptState::Search {
                mut query,
                saved_cx,
                saved_cy,
                case_sensitive,
            } => {
                let first_line = normalized.lines().next().unwrap_or("");
                query.push_str(first_line);
                self.last_search_query = query.clone();
                self.viewport_scrolled_by_mouse = false;
                if let Some((match_cx, match_cy)) =
                    self.buffer
                        .find_with_case(&query, saved_cx, saved_cy, true, case_sensitive)
                {
                    self.cx = match_cx;
                    self.cy = match_cy;
                    self.desired_cx = self.visual_cx();
                } else {
                    self.cx = saved_cx;
                    self.cy = saved_cy;
                    self.desired_cx = self.visual_cx();
                }
                self.prompt = PromptState::Search {
                    query,
                    saved_cx,
                    saved_cy,
                    case_sensitive,
                };
                return;
            }
            PromptState::GotoLine { mut input } => {
                for c in normalized.chars().filter(char::is_ascii_digit) {
                    input.push(c);
                }
                self.prompt = PromptState::GotoLine { input };
                return;
            }
            PromptState::ConfirmSudoSave { .. } => return,
            PromptState::None => {}
        }

        self.quit_confirm_pending = false;
        self.status_message = None;
        self.viewport_scrolled_by_mouse = false;
        self.buffer.break_undo_coalesce();

        if let Some(sel) = self.active_selection() {
            let (start, end) = sel.ordered();
            self.buffer.record_snapshot(self.cx, self.cy);
            let pos = self.buffer.delete_range_no_snapshot(start, end);
            self.selection = None;
            let (new_cx, new_cy) =
                self.buffer
                    .insert_str_no_snapshot(pos.col, pos.row, &normalized);
            self.cx = new_cx;
            self.cy = new_cy;
            self.desired_cx = self.visual_cx();
        } else {
            let (new_cx, new_cy) = self.buffer.insert_str(self.cx, self.cy, &normalized);
            self.cx = new_cx;
            self.cy = new_cy;
            self.desired_cx = self.visual_cx();
        }
    }

    /// Processes a mouse event (`Down`, `Drag`, `ScrollUp`, `ScrollDown`) against the editor state.
    pub fn handle_mouse_event(&mut self, mouse: MouseEvent, cols: u16, rows: u16) {
        if !matches!(mouse.kind, MouseEventKind::Moved | MouseEventKind::Up(_)) {
            self.show_welcome = false;
        }
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let Some(pos) =
                    self.screen_to_buffer_pos_with_cols(mouse.column, mouse.row, cols, rows)
                else {
                    return;
                };
                self.quit_confirm_pending = false;
                self.status_message = None;
                self.viewport_scrolled_by_mouse = false;
                self.buffer.break_undo_coalesce();

                if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                    let anchor = self
                        .selection
                        .map_or(Position::new(self.cy, self.cx), |s| s.anchor);
                    self.cy = pos.row;
                    self.cx = pos.col;
                    self.desired_cx = self.visual_cx();
                    self.selection = if anchor == pos {
                        None
                    } else {
                        Some(Selection::new(anchor, pos))
                    };
                    self.last_click = None;
                    return;
                }

                let now = Instant::now();
                let click_count = match self.last_click {
                    Some((prev_time, prev_pos, count))
                        if now.duration_since(prev_time).as_millis() <= DOUBLE_CLICK_MS
                            && prev_pos.row == pos.row
                            && (count == 2 || prev_pos.col == pos.col) =>
                    {
                        if count >= 3 {
                            1
                        } else {
                            count + 1
                        }
                    }
                    _ => 1,
                };
                self.last_click = Some((now, pos, click_count));

                match click_count {
                    1 => {
                        self.selection = None;
                        self.cy = pos.row;
                        self.cx = pos.col;
                        self.desired_cx = self.visual_cx();
                    }
                    2 => {
                        let (w_start, w_end) = self.buffer.word_span_at(pos.col, pos.row);
                        self.cy = pos.row;
                        self.cx = w_end;
                        self.desired_cx = self.visual_cx();
                        let sel = Selection::new(
                            Position::new(pos.row, w_start),
                            Position::new(pos.row, w_end),
                        );
                        self.selection = if sel.is_empty() { None } else { Some(sel) };
                    }
                    _ => {
                        let row_len = self.buffer.get_row(pos.row).map_or(0, |r| r.len);
                        self.cy = pos.row;
                        self.cx = row_len;
                        self.desired_cx = self.visual_cx();
                        let sel = Selection::new(
                            Position::new(pos.row, 0),
                            Position::new(pos.row, row_len),
                        );
                        self.selection = if sel.is_empty() { None } else { Some(sel) };
                    }
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                let Some(pos) =
                    self.screen_to_buffer_pos_with_cols(mouse.column, mouse.row, cols, rows)
                else {
                    return;
                };
                self.viewport_scrolled_by_mouse = false;
                let anchor = self
                    .selection
                    .map_or(Position::new(self.cy, self.cx), |s| s.anchor);
                self.cy = pos.row;
                self.cx = pos.col;
                self.desired_cx = self.visual_cx();
                self.selection = if anchor == pos {
                    None
                } else {
                    Some(Selection::new(anchor, pos))
                };
            }
            MouseEventKind::ScrollUp => {
                if mouse
                    .modifiers
                    .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT)
                {
                    self.scroll_horizontal(false);
                } else {
                    self.viewport_scrolled_by_mouse = true;
                    self.row_offset = self.row_offset.saturating_sub(MOUSE_SCROLL_LINES);
                }
            }
            MouseEventKind::ScrollDown => {
                if mouse
                    .modifiers
                    .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT)
                {
                    self.scroll_horizontal(true);
                } else {
                    self.viewport_scrolled_by_mouse = true;
                    let max_offset = self.buffer.len().saturating_sub(1);
                    self.row_offset = (self.row_offset + MOUSE_SCROLL_LINES).min(max_offset);
                }
            }
            MouseEventKind::ScrollLeft => {
                self.scroll_horizontal(false);
            }
            MouseEventKind::ScrollRight => {
                self.scroll_horizontal(true);
            }
            _ => {}
        }
    }

    fn scroll_horizontal(&mut self, right: bool) {
        if self.soft_wrap {
            return;
        }
        self.viewport_scrolled_by_mouse = true;
        let effective_right = if self.config.invert_horizontal_scroll {
            !right
        } else {
            right
        };
        if effective_right {
            let max_rx = (0..self.buffer.len())
                .filter_map(|i| self.buffer.get_row(i))
                .map(|r| r.render_len)
                .max()
                .unwrap_or(0);
            let max_offset = max_rx.saturating_sub(1);
            self.col_offset = (self.col_offset + MOUSE_H_SCROLL_COLS).min(max_offset);
        } else {
            self.col_offset = self.col_offset.saturating_sub(MOUSE_H_SCROLL_COLS);
        }
    }

    fn trigger_word_left_raw(&mut self) {
        self.buffer.break_undo_coalesce();
        let (new_cx, new_cy) = self.buffer.word_boundary_left(self.cx, self.cy);
        self.cx = new_cx;
        self.cy = new_cy;
        self.desired_cx = self.visual_cx();
    }

    fn trigger_word_right_raw(&mut self) {
        self.buffer.break_undo_coalesce();
        let (new_cx, new_cy) = self.buffer.word_boundary_right(self.cx, self.cy);
        self.cx = new_cx;
        self.cy = new_cy;
        self.desired_cx = self.visual_cx();
    }

    /// Moves the cursor to the previous word boundary, clearing any active selection.
    pub fn trigger_word_left(&mut self) {
        self.selection = None;
        self.trigger_word_left_raw();
    }

    /// Moves the cursor to the next word boundary, clearing any active selection.
    pub fn trigger_word_right(&mut self) {
        self.selection = None;
        self.trigger_word_right_raw();
    }

    /// Deletes the word to the left of the cursor (or the active selection).
    pub fn trigger_delete_word_left(&mut self) {
        if self.active_selection().is_some() {
            self.backspace();
            return;
        }
        if let Some((new_cx, new_cy)) = self.buffer.delete_word_left(self.cx, self.cy) {
            self.cx = new_cx;
            self.cy = new_cy;
            self.desired_cx = self.visual_cx();
        }
    }

    /// Deletes the word to the right of the cursor (or the active selection).
    pub fn trigger_delete_word_right(&mut self) {
        if self.active_selection().is_some() {
            self.delete_forward();
            return;
        }
        self.buffer.delete_word_right(self.cx, self.cy);
        self.desired_cx = self.visual_cx();
    }

    /// Opens the interactive status-bar Go-To-Line prompt.
    pub fn trigger_goto_line(&mut self) {
        self.prompt = PromptState::GotoLine {
            input: String::new(),
        };
        self.status_message = None;
    }

    /// Opens the interactive search prompt, restoring any previous search query from the current session.
    pub fn trigger_find(&mut self) {
        let saved_cx = self.cx;
        let saved_cy = self.cy;
        let query = self.last_search_query.clone();
        let case_sensitive = self.last_search_case_sensitive;
        if !query.is_empty()
            && let Some((match_cx, match_cy)) =
                self.buffer
                    .find_with_case(&query, saved_cx, saved_cy, true, case_sensitive)
        {
            self.cx = match_cx;
            self.cy = match_cy;
            self.desired_cx = self.visual_cx();
        }
        self.prompt = PromptState::Search {
            query,
            saved_cx,
            saved_cy,
            case_sensitive,
        };
        self.status_message = None;
    }

    /// Translates a `KeyEvent` into a unified `EditorCommand`, checking shifted selection
    /// movement and `Config` action bindings.
    pub fn resolve_command(&self, key: KeyEvent) -> EditorCommand {
        if key.modifiers.contains(KeyModifiers::SHIFT)
            && key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Left | KeyCode::Right)
        {
            return EditorCommand::MoveWord {
                forward: key.code == KeyCode::Right,
                select: true,
            };
        }

        if let Some(action) = self.config.action_for_key(key) {
            return EditorCommand::Action(action);
        }

        match (key.code, key.modifiers) {
            (KeyCode::Enter, _) => EditorCommand::InsertNewline,
            (KeyCode::Backspace, _) => EditorCommand::Backspace,
            (KeyCode::Delete, _) => EditorCommand::Delete,
            (KeyCode::Tab, _) => EditorCommand::InsertTab,
            (
                KeyCode::Up
                | KeyCode::Down
                | KeyCode::Left
                | KeyCode::Right
                | KeyCode::Home
                | KeyCode::End
                | KeyCode::PageUp
                | KeyCode::PageDown,
                modifiers,
            ) if !modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                EditorCommand::Move {
                    code: key.code,
                    select: modifiers.contains(KeyModifiers::SHIFT),
                }
            }
            (KeyCode::Char(c), modifiers) if is_printable_text_input(c, modifiers) => {
                EditorCommand::InsertChar(c)
            }
            _ => EditorCommand::Noop,
        }
    }

    /// Toggles the centered keybinding help overlay (`F1` / `Alt+H`).
    pub fn trigger_toggle_help(&mut self) {
        self.show_welcome = false;
        self.show_help = !self.show_help;
    }

    /// Toggles soft line wrapping (`Alt+W`).
    pub fn trigger_toggle_wrap(&mut self) {
        self.soft_wrap = !self.soft_wrap;
        if self.soft_wrap {
            self.col_offset = 0;
            self.status_message = Some("Soft wrap enabled.".to_string());
        } else {
            self.status_message = Some("Soft wrap disabled.".to_string());
        }
    }

    /// Executes a single `Action` and returns `true` if subsequent chained actions should continue.
    pub fn execute_action(&mut self, action: Action) -> bool {
        match action {
            Action::Quit => {
                self.trigger_quit();
                false
            }
            Action::Save => self.trigger_save(),
            Action::Undo => {
                self.trigger_undo();
                true
            }
            Action::Redo => {
                self.trigger_redo();
                true
            }
            Action::Find => {
                self.trigger_find();
                false
            }
            Action::Copy => {
                self.trigger_copy();
                true
            }
            Action::Cut => {
                self.trigger_cut();
                true
            }
            Action::Paste => {
                self.trigger_paste();
                true
            }
            Action::SelectAll => {
                self.trigger_select_all();
                true
            }
            Action::CycleCase => {
                self.trigger_cycle_case();
                true
            }
            Action::DuplicateLine => {
                self.trigger_duplicate_line();
                true
            }
            Action::DeleteLine => {
                self.trigger_delete_line();
                true
            }
            Action::MoveLineUp => {
                self.trigger_move_line_up();
                true
            }
            Action::MoveLineDown => {
                self.trigger_move_line_down();
                true
            }
            Action::InsertLineBelow => {
                self.trigger_insert_line_below();
                true
            }
            Action::InsertLineAbove => {
                self.trigger_insert_line_above();
                true
            }
            Action::Indent => {
                self.trigger_indent();
                true
            }
            Action::Unindent => {
                self.trigger_unindent();
                true
            }
            Action::WordLeft => {
                self.trigger_word_left();
                true
            }
            Action::WordRight => {
                self.trigger_word_right();
                true
            }
            Action::DeleteWordLeft => {
                self.trigger_delete_word_left();
                true
            }
            Action::DeleteWordRight => {
                self.trigger_delete_word_right();
                true
            }
            Action::GotoLine => {
                self.trigger_goto_line();
                false
            }
            Action::ToggleHelp => {
                self.trigger_toggle_help();
                false
            }
            Action::ToggleWrap => {
                self.trigger_toggle_wrap();
                true
            }
        }
    }

    /// Processes a single key event against the current editor state.
    pub fn handle_key_event(&mut self, key: KeyEvent, viewport_rows: usize) {
        if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
            return;
        }

        if self.show_help {
            let is_quit_or_help = self.config.actions_for_key(key).is_some_and(|acts| {
                acts.contains(&Action::Quit) || acts.contains(&Action::ToggleHelp)
            });
            if is_quit_or_help
                || matches!(key.code, KeyCode::Esc | KeyCode::F(1))
                || (matches!(key.code, KeyCode::Char('h' | 'H'))
                    && key.modifiers.contains(KeyModifiers::ALT))
                || (matches!(key.code, KeyCode::Char('q' | 'Q'))
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT))
            {
                self.show_help = false;
            }
            return;
        }

        if self.show_welcome {
            self.show_welcome = false;
            if key.code == KeyCode::Esc
                && self.prompt == PromptState::None
                && self.selection.is_none()
            {
                return;
            }
        }

        if self.prompt != PromptState::None {
            if self
                .config
                .actions_for_key(key)
                .is_some_and(|acts| acts.contains(&Action::Quit))
            {
                self.prompt = PromptState::None;
                self.desired_cx = self.visual_cx();
                self.status_message = None;
                self.snap_viewport_to_cursor(viewport_rows);
                return;
            }
            if self
                .config
                .actions_for_key(key)
                .is_some_and(|acts| acts.contains(&Action::Paste))
            {
                let text = self.clipboard.get_text();
                self.handle_paste_event(&text);
                self.snap_viewport_to_cursor(viewport_rows);
                return;
            }
        }

        match self.prompt.clone() {
            PromptState::SaveAs { mut input } => {
                match key.code {
                    KeyCode::Esc => {
                        self.prompt = PromptState::None;
                        self.status_message = Some("Save aborted.".to_string());
                    }
                    KeyCode::Enter => {
                        let trimmed = input.trim().to_string();
                        self.prompt = PromptState::None;
                        if trimmed.is_empty() {
                            self.status_message =
                                Some("Save aborted: empty file name.".to_string());
                        } else {
                            let res = self.buffer.save_as(&trimmed);
                            self.handle_save_result(&trimmed, res);
                        }
                    }
                    KeyCode::Backspace => {
                        input.pop();
                        self.prompt = PromptState::SaveAs { input };
                    }
                    KeyCode::Char(c) if is_printable_text_input(c, key.modifiers) => {
                        input.push(c);
                        self.prompt = PromptState::SaveAs { input };
                    }
                    _ => {}
                }
                return;
            }
            PromptState::ConfirmSudoSave { path } => {
                match key.code {
                    KeyCode::Char('y' | 'Y') | KeyCode::Enter
                        if !key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                    {
                        self.prompt = PromptState::None;
                        match self.buffer.save_with_sudo(&path) {
                            Ok(bytes) => {
                                let (tab_width, _) = self
                                    .config
                                    .resolve_filetype_settings(self.buffer.filename.as_deref());
                                self.buffer.set_tab_width(tab_width);
                                self.status_message =
                                    Some(format!("Wrote {bytes} bytes to {path} (sudo)"));
                            }
                            Err(err) => {
                                if let Some(backup) = self.buffer.write_emergency_backup(&path) {
                                    self.status_message = Some(format!(
                                        "Sudo save error: {err} (backup saved to {backup})"
                                    ));
                                } else {
                                    self.status_message = Some(format!("Sudo save error: {err}"));
                                }
                            }
                        }
                    }
                    KeyCode::Char('n' | 'N') | KeyCode::Esc => {
                        self.prompt = PromptState::None;
                        self.status_message = Some("Save aborted (permission denied).".to_string());
                    }
                    _ => {}
                }
                return;
            }
            PromptState::Search {
                mut query,
                saved_cx,
                saved_cy,
                mut case_sensitive,
            } => {
                match key.code {
                    KeyCode::Esc => {
                        self.cx = saved_cx;
                        self.cy = saved_cy;
                        self.desired_cx = self.visual_cx();
                        self.prompt = PromptState::None;
                        self.status_message = Some("Search canceled.".to_string());
                        self.snap_viewport_to_cursor(viewport_rows);
                    }
                    KeyCode::Enter => {
                        self.desired_cx = self.visual_cx();
                        self.prompt = PromptState::None;
                        self.status_message = None;
                        self.snap_viewport_to_cursor(viewport_rows);
                    }
                    KeyCode::Char('c' | 'C') if key.modifiers.contains(KeyModifiers::ALT) => {
                        case_sensitive = !case_sensitive;
                        self.last_search_case_sensitive = case_sensitive;
                        if let Some((match_cx, match_cy)) = self.buffer.find_with_case(
                            &query,
                            saved_cx,
                            saved_cy,
                            true,
                            case_sensitive,
                        ) {
                            self.cx = match_cx;
                            self.cy = match_cy;
                            self.desired_cx = self.visual_cx();
                        } else {
                            self.cx = saved_cx;
                            self.cy = saved_cy;
                            self.desired_cx = self.visual_cx();
                        }
                        self.prompt = PromptState::Search {
                            query,
                            saved_cx,
                            saved_cy,
                            case_sensitive,
                        };
                        self.snap_viewport_to_cursor(viewport_rows);
                    }
                    KeyCode::Delete => {
                        query.clear();
                        self.last_search_query.clear();
                        self.cx = saved_cx;
                        self.cy = saved_cy;
                        self.desired_cx = self.visual_cx();
                        self.prompt = PromptState::Search {
                            query,
                            saved_cx,
                            saved_cy,
                            case_sensitive,
                        };
                        self.snap_viewport_to_cursor(viewport_rows);
                    }
                    KeyCode::Backspace
                        if key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                    {
                        query.clear();
                        self.last_search_query.clear();
                        self.cx = saved_cx;
                        self.cy = saved_cy;
                        self.desired_cx = self.visual_cx();
                        self.prompt = PromptState::Search {
                            query,
                            saved_cx,
                            saved_cy,
                            case_sensitive,
                        };
                        self.snap_viewport_to_cursor(viewport_rows);
                    }
                    KeyCode::Char('u' | 'U' | 'w' | 'W' | 'd' | 'D')
                        if key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                    {
                        query.clear();
                        self.last_search_query.clear();
                        self.cx = saved_cx;
                        self.cy = saved_cy;
                        self.desired_cx = self.visual_cx();
                        self.prompt = PromptState::Search {
                            query,
                            saved_cx,
                            saved_cy,
                            case_sensitive,
                        };
                        self.snap_viewport_to_cursor(viewport_rows);
                    }
                    KeyCode::Down | KeyCode::Right => {
                        if let Some((match_cx, match_cy)) = self.buffer.find_with_case(
                            &query,
                            self.cx + 1,
                            self.cy,
                            true,
                            case_sensitive,
                        ) {
                            self.cx = match_cx;
                            self.cy = match_cy;
                            self.desired_cx = self.visual_cx();
                        }
                        self.snap_viewport_to_cursor(viewport_rows);
                    }
                    KeyCode::Up | KeyCode::Left => {
                        if let Some((match_cx, match_cy)) = self.buffer.find_with_case(
                            &query,
                            self.cx,
                            self.cy,
                            false,
                            case_sensitive,
                        ) {
                            self.cx = match_cx;
                            self.cy = match_cy;
                            self.desired_cx = self.visual_cx();
                        }
                        self.snap_viewport_to_cursor(viewport_rows);
                    }
                    KeyCode::Backspace => {
                        query.pop();
                        self.last_search_query = query.clone();
                        if let Some((match_cx, match_cy)) = self.buffer.find_with_case(
                            &query,
                            saved_cx,
                            saved_cy,
                            true,
                            case_sensitive,
                        ) {
                            self.cx = match_cx;
                            self.cy = match_cy;
                            self.desired_cx = self.visual_cx();
                        } else {
                            self.cx = saved_cx;
                            self.cy = saved_cy;
                            self.desired_cx = self.visual_cx();
                        }
                        self.prompt = PromptState::Search {
                            query,
                            saved_cx,
                            saved_cy,
                            case_sensitive,
                        };
                        self.snap_viewport_to_cursor(viewport_rows);
                    }
                    KeyCode::Char(c) if is_printable_text_input(c, key.modifiers) => {
                        query.push(c);
                        self.last_search_query = query.clone();
                        if let Some((match_cx, match_cy)) = self.buffer.find_with_case(
                            &query,
                            saved_cx,
                            saved_cy,
                            true,
                            case_sensitive,
                        ) {
                            self.cx = match_cx;
                            self.cy = match_cy;
                            self.desired_cx = self.visual_cx();
                        } else {
                            self.cx = saved_cx;
                            self.cy = saved_cy;
                            self.desired_cx = self.visual_cx();
                        }
                        self.prompt = PromptState::Search {
                            query,
                            saved_cx,
                            saved_cy,
                            case_sensitive,
                        };
                        self.snap_viewport_to_cursor(viewport_rows);
                    }
                    _ => {}
                }
                return;
            }
            PromptState::GotoLine { mut input } => {
                match key.code {
                    KeyCode::Esc => {
                        self.prompt = PromptState::None;
                        self.status_message = Some("Go to line canceled.".to_string());
                    }
                    KeyCode::Enter => {
                        let trimmed = input.trim();
                        self.prompt = PromptState::None;
                        if let Ok(line_num) = trimmed.parse::<usize>()
                            && line_num > 0
                        {
                            if self.buffer.is_empty() {
                                self.cy = 0;
                                self.cx = 0;
                                self.desired_cx = 0;
                            } else {
                                self.cy = (line_num - 1).min(self.buffer.len() - 1);
                                self.cx = self
                                    .buffer
                                    .get_row(self.cy)
                                    .map_or(0, |row| row.rx_to_cx(self.desired_cx));
                            }
                            self.status_message = None;
                            self.snap_viewport_to_cursor(viewport_rows);
                        } else {
                            self.status_message = Some("Invalid line number.".to_string());
                        }
                    }
                    KeyCode::Backspace => {
                        input.pop();
                        self.prompt = PromptState::GotoLine { input };
                    }
                    KeyCode::Char(c)
                        if c.is_ascii_digit()
                            && !key
                                .modifiers
                                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                    {
                        input.push(c);
                        self.prompt = PromptState::GotoLine { input };
                    }
                    _ => {}
                }
                return;
            }
            PromptState::None => {}
        }

        let is_shifted_word_move = key.modifiers.contains(KeyModifiers::SHIFT)
            && key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Left | KeyCode::Right);

        if !is_shifted_word_move
            && let Some(actions) = self.config.actions_for_key(key).map(|s| s.to_vec())
        {
            if actions.first() != Some(&Action::Quit) {
                self.quit_confirm_pending = false;
                self.status_message = None;
            }
            for action in actions {
                let can_continue = self.execute_action(action);
                if !can_continue || self.should_quit || self.prompt != PromptState::None {
                    break;
                }
            }
            self.snap_viewport_to_cursor(viewport_rows);
            return;
        }

        let command = self.resolve_command(key);

        if command != EditorCommand::Action(Action::Quit) {
            self.quit_confirm_pending = false;
            if command != EditorCommand::Noop {
                self.status_message = None;
            }
        }

        match command {
            EditorCommand::Action(action) => {
                self.execute_action(action);
                self.snap_viewport_to_cursor(viewport_rows);
            }
            EditorCommand::Move { code, select } => {
                self.move_cursor_with_selection(code, viewport_rows, select);
                self.snap_viewport_to_cursor(viewport_rows);
            }
            EditorCommand::MoveWord { forward, select } => {
                self.move_word_with_selection(forward, select);
                self.snap_viewport_to_cursor(viewport_rows);
            }
            EditorCommand::InsertChar(c) => {
                self.insert_char(c);
                self.snap_viewport_to_cursor(viewport_rows);
            }
            EditorCommand::InsertNewline => {
                self.insert_newline();
                self.snap_viewport_to_cursor(viewport_rows);
            }
            EditorCommand::Backspace => {
                self.backspace();
                self.snap_viewport_to_cursor(viewport_rows);
            }
            EditorCommand::Delete => {
                self.delete_forward();
                self.snap_viewport_to_cursor(viewport_rows);
            }
            EditorCommand::InsertTab => {
                self.insert_tab();
                self.snap_viewport_to_cursor(viewport_rows);
            }
            EditorCommand::Noop => {}
        }
    }

    /// Queues configured background and foreground theme colors onto `stdout`.
    fn apply_editor_theme(&self, stdout: &mut std::io::Stdout) -> Result<()> {
        if let Some((r, g, b)) = self.config.theme.background {
            queue!(stdout, SetBackgroundColor(Color::Rgb { r, g, b }))?;
        } else {
            queue!(stdout, SetBackgroundColor(Color::Reset))?;
        }
        if let Some((r, g, b)) = self.config.theme.foreground {
            queue!(stdout, SetForegroundColor(Color::Rgb { r, g, b }))?;
        } else {
            queue!(stdout, SetForegroundColor(Color::Reset))?;
        }
        Ok(())
    }

    /// Flushes all visual updates to the terminal in a single synchronized batch.
    fn refresh_screen(&mut self) -> Result<()> {
        let (cols, rows) = Terminal::size()?;
        let (text_cols, text_rows) = self.text_viewport(cols, rows);
        if !self.viewport_scrolled_by_mouse {
            self.scroll(text_cols, text_rows);
        }

        let mut stdout = stdout();

        queue!(
            stdout,
            BeginSynchronizedUpdate,
            cursor::Hide,
            cursor::MoveTo(0, 0)
        )?;

        if let Some(osc52) = self.clipboard.take_osc52_sequence() {
            queue!(stdout, Print(osc52))?;
        }

        if self.config.show_tab_line {
            self.draw_tab_line(&mut stdout, cols)?;
        }
        self.draw_rows(&mut stdout, cols, rows)?;
        let show_prompt_row = rows >= 2;
        let status_row = if show_prompt_row {
            rows.saturating_sub(2)
        } else {
            rows.saturating_sub(1)
        };
        queue!(stdout, cursor::MoveTo(0, status_row))?;
        self.draw_status_bar(&mut stdout, cols, false)?;
        if show_prompt_row {
            queue!(stdout, cursor::MoveTo(0, rows.saturating_sub(1)))?;
            self.draw_prompt_bar(&mut stdout, cols)?;
        }

        if self.show_help {
            let box_lines = self.format_help_box();
            self.draw_overlay_box(&mut stdout, cols, rows, &box_lines)?;
        } else if self.show_welcome {
            let box_lines = self.format_welcome_box();
            self.draw_overlay_box(&mut stdout, cols, rows, &box_lines)?;
        }

        let cursor_h_visible = self.has_prompt_bar() || self.soft_wrap || {
            let rx = self.visual_cx();
            let cols_bound = text_cols.max(1);
            rx >= self.col_offset && rx < self.col_offset + cols_bound
        };
        if !self.show_help && self.is_cursor_visible(text_rows) && cursor_h_visible {
            let (screen_cx, screen_cy) = self.active_cursor_screen_position(cols, rows);
            queue!(stdout, cursor::MoveTo(screen_cx, screen_cy), cursor::Show)?;
        }

        queue!(stdout, EndSynchronizedUpdate)?;
        stdout.flush()?;
        Ok(())
    }

    /// Draws the top 1-row tab line.
    fn draw_tab_line(&self, stdout: &mut std::io::Stdout, cols: u16) -> Result<()> {
        let cols_usize = cols as usize;
        if cols_usize == 0 {
            return Ok(());
        }
        let name = self.buffer.filename.as_deref().unwrap_or("[No Name]");
        let dirty = if self.buffer.dirty { "[*]" } else { "" };
        let active_tab = format!(" {name}{dirty} ");
        let (clean_tab, tab_w) = truncate_to_display_width(&active_tab, cols_usize);

        self.apply_editor_theme(stdout)?;
        if let Some((r, g, b)) = self.config.theme.tab_bg.or(self.config.theme.status_bg) {
            queue!(stdout, SetBackgroundColor(Color::Rgb { r, g, b }))?;
        }
        if let Some((r, g, b)) = self.config.theme.tab_fg.or(self.config.theme.foreground) {
            queue!(stdout, SetForegroundColor(Color::Rgb { r, g, b }))?;
        }

        queue!(
            stdout,
            SetAttribute(Attribute::Bold),
            Print(clean_tab),
            SetAttribute(Attribute::NormalIntensity)
        )?;

        if tab_w < cols_usize {
            let sep = "│";
            let sep_w = str_display_width(sep);
            if tab_w + sep_w <= cols_usize {
                if let Some((r, g, b)) = self.config.theme.gutter_fg {
                    queue!(stdout, SetForegroundColor(Color::Rgb { r, g, b }))?;
                }
                queue!(stdout, Print(sep))?;
                let pad = " ".repeat(cols_usize - tab_w - sep_w);
                queue!(stdout, Print(pad))?;
            } else {
                let pad = " ".repeat(cols_usize - tab_w);
                queue!(stdout, Print(pad))?;
            }
        }

        queue!(stdout, ResetColor)?;
        Ok(())
    }

    /// Draws a centered modal box (welcome popup or help overlay) over the text viewport.
    fn draw_overlay_box(
        &self,
        stdout: &mut std::io::Stdout,
        cols: u16,
        rows: u16,
        box_lines: &[String],
    ) -> Result<()> {
        let box_h = box_lines.len();
        let box_w = box_lines.first().map_or(0, |l| str_display_width(l));
        if box_w == 0 || box_h == 0 || (cols as usize) < box_w || (rows as usize) < box_h {
            return Ok(());
        }

        let start_col = ((cols as usize) - box_w) / 2;
        let start_row = ((rows as usize) - box_h) / 2;

        let default_box_fg = if self.highlighter.is_light() {
            (8, 8, 8)
        } else {
            (188, 190, 196)
        };
        let default_border_fg = if crate::highlighter::is_linux_console() {
            (170, 170, 170)
        } else if self.highlighter.is_contrast() && self.highlighter.is_light() {
            (0, 0, 0)
        } else if self.highlighter.is_contrast() {
            (255, 255, 255)
        } else if self.highlighter.is_light() {
            (118, 122, 138)
        } else {
            (75, 80, 89)
        };

        let fg = self.config.theme.foreground.unwrap_or(default_box_fg);
        let border_fg = self.config.theme.gutter_fg.unwrap_or(default_border_fg);

        if let Some((r, g, b)) = self.config.theme.status_bg.or(self.config.theme.background) {
            queue!(stdout, SetBackgroundColor(Color::Rgb { r, g, b }))?;
        } else {
            queue!(stdout, SetBackgroundColor(Color::Reset))?;
        }

        for (idx, line) in box_lines.iter().enumerate() {
            let row_y = (start_row + idx).min(u16::MAX as usize) as u16;
            let col_x = start_col.min(u16::MAX as usize) as u16;
            queue!(stdout, cursor::MoveTo(col_x, row_y))?;

            if idx == 0 || idx + 1 == box_h {
                queue!(
                    stdout,
                    SetForegroundColor(Color::Rgb {
                        r: border_fg.0,
                        g: border_fg.1,
                        b: border_fg.2
                    }),
                    Print(line)
                )?;
            } else {
                let mut chars = line.chars();
                let left_border = chars.next().unwrap_or('│');
                let rest: String = chars.collect();
                let mut rev = rest.chars();
                let right_border = rev.next_back().unwrap_or('│');
                let inner: String = rev.collect();

                queue!(
                    stdout,
                    SetForegroundColor(Color::Rgb {
                        r: border_fg.0,
                        g: border_fg.1,
                        b: border_fg.2
                    }),
                    Print(left_border),
                    SetForegroundColor(Color::Rgb {
                        r: fg.0,
                        g: fg.1,
                        b: fg.2
                    }),
                    Print(inner),
                    SetForegroundColor(Color::Rgb {
                        r: border_fg.0,
                        g: border_fg.1,
                        b: border_fg.2
                    }),
                    Print(right_border)
                )?;
            }
        }

        queue!(stdout, ResetColor)?;
        Ok(())
    }

    fn draw_row_content(
        &self,
        stdout: &mut std::io::Stdout,
        file_row: usize,
        buffer_row: &crate::buffer::Row,
        col_offset: usize,
        text_cols: usize,
        syntax_name: &str,
    ) -> Result<usize> {
        let search_query = match &self.prompt {
            PromptState::Search {
                query,
                case_sensitive,
                ..
            } if !query.is_empty() => Some((query.as_str(), *case_sensitive)),
            _ => None,
        };

        let ctx = RowRenderContext {
            row: buffer_row,
            file_row,
            col_offset,
            max_cols: text_cols,
            syntax_enabled: self.highlighter.is_enabled(),
            syntax_name,
            selection: self.active_selection(),
            search_query,
            default_fg: self.config.theme.foreground,
            default_bg: self.config.theme.background,
            selection_bg: self.config.theme.selection_bg,
            selection_fg: self.config.theme.selection_fg,
        };

        let spans = self.highlighter.compose_row_spans(&ctx);
        let mut prev_style = CellStyle {
            fg: self.config.theme.foreground,
            bg: self.config.theme.background,
            reverse: false,
        };
        let mut printed_cols = 0usize;

        for span in spans {
            if span.style.reverse != prev_style.reverse {
                if span.style.reverse {
                    queue!(stdout, SetAttribute(Attribute::Reverse))?;
                } else {
                    queue!(stdout, SetAttribute(Attribute::NoReverse))?;
                }
            }
            if span.style.bg != prev_style.bg {
                if let Some((r, g, b)) = span.style.bg {
                    queue!(stdout, SetBackgroundColor(Color::Rgb { r, g, b }))?;
                } else {
                    queue!(stdout, SetBackgroundColor(Color::Reset))?;
                }
            }
            if span.style.fg != prev_style.fg {
                if let Some((r, g, b)) = span.style.fg {
                    queue!(stdout, SetForegroundColor(Color::Rgb { r, g, b }))?;
                } else {
                    queue!(stdout, SetForegroundColor(Color::Reset))?;
                }
            }
            printed_cols += str_display_width(&span.text);
            queue!(stdout, Print(&span.text))?;
            prev_style = span.style;
        }

        if prev_style.reverse {
            queue!(stdout, SetAttribute(Attribute::NoReverse))?;
        }
        self.apply_editor_theme(stdout)?;
        Ok(printed_cols)
    }

    fn draw_gutter_cell(&self, stdout: &mut std::io::Stdout, gutter: &str) -> Result<()> {
        if let Some((r, g, b)) = self.config.theme.gutter_bg.or(self.config.theme.background) {
            queue!(stdout, SetBackgroundColor(Color::Rgb { r, g, b }))?;
        } else {
            queue!(stdout, SetBackgroundColor(Color::Reset))?;
        }
        if let Some((r, g, b)) = self.config.theme.gutter_fg {
            queue!(
                stdout,
                SetForegroundColor(Color::Rgb { r, g, b }),
                Print(gutter)
            )?;
        } else {
            queue!(
                stdout,
                SetAttribute(Attribute::Dim),
                Print(gutter),
                SetAttribute(Attribute::NormalIntensity)
            )?;
        }
        self.apply_editor_theme(stdout)?;
        Ok(())
    }

    /// Handles drawing the line-number gutter and text buffer rows.
    fn draw_rows(&self, stdout: &mut std::io::Stdout, cols: u16, rows: u16) -> Result<()> {
        let (text_cols, text_rows) = self.text_viewport(cols, rows);
        let gutter_w = self.gutter_width();
        let syntax_name = self.detected_syntax_name();
        let top_row = self.first_text_screen_row() as usize;

        if self.soft_wrap {
            let wrap_cols = text_cols.max(1);
            let mut screen_y = 0usize;
            let mut file_row = self.row_offset;
            while screen_y < text_rows {
                if let Some(buffer_row) = self.buffer.get_row(file_row) {
                    let segs = self.row_wrap_segments(file_row, wrap_cols);
                    for (seg, &(seg_start, seg_end)) in segs.iter().enumerate() {
                        if screen_y >= text_rows {
                            break;
                        }
                        let term_row = (top_row + screen_y).min(u16::MAX as usize) as u16;
                        queue!(stdout, cursor::MoveTo(0, term_row))?;
                        self.apply_editor_theme(stdout)?;
                        let gutter = if seg == 0 {
                            self.format_gutter_line(file_row)
                        } else {
                            self.format_continuation_gutter()
                        };
                        self.draw_gutter_cell(stdout, &gutter)?;
                        let seg_width = seg_end.saturating_sub(seg_start);
                        let printed_cols = self.draw_row_content(
                            stdout,
                            file_row,
                            buffer_row,
                            seg_start,
                            seg_width,
                            &syntax_name,
                        )?;
                        if printed_cols < text_cols {
                            queue!(stdout, Clear(ClearType::UntilNewLine))?;
                        }
                        screen_y += 1;
                    }
                    file_row += 1;
                } else if self.buffer.is_empty() && file_row == 0 && screen_y == 0 {
                    let term_row = (top_row + screen_y).min(u16::MAX as usize) as u16;
                    queue!(stdout, cursor::MoveTo(0, term_row))?;
                    self.apply_editor_theme(stdout)?;
                    let gutter = self.format_gutter_line(0);
                    self.draw_gutter_cell(stdout, &gutter)?;
                    if text_cols > 0 {
                        queue!(stdout, Clear(ClearType::UntilNewLine))?;
                    }
                    screen_y += 1;
                    file_row += 1;
                } else {
                    let term_row = (top_row + screen_y).min(u16::MAX as usize) as u16;
                    queue!(stdout, cursor::MoveTo(0, term_row))?;
                    self.apply_editor_theme(stdout)?;
                    let blank_gutter = " ".repeat(gutter_w);
                    self.draw_gutter_cell(stdout, &blank_gutter)?;
                    if text_cols > 0 {
                        queue!(stdout, Clear(ClearType::UntilNewLine))?;
                    }
                    screen_y += 1;
                }
            }
            queue!(stdout, ResetColor)?;
            return Ok(());
        }

        for row in 0..text_rows {
            let file_row = self.row_offset + row;
            let term_row = (top_row + row).min(u16::MAX as usize) as u16;
            queue!(stdout, cursor::MoveTo(0, term_row))?;
            self.apply_editor_theme(stdout)?;

            let mut printed_cols = 0usize;
            if let Some(buffer_row) = self.buffer.get_row(file_row) {
                let gutter = self.format_gutter_line(file_row);
                self.draw_gutter_cell(stdout, &gutter)?;
                printed_cols = self.draw_row_content(
                    stdout,
                    file_row,
                    buffer_row,
                    self.col_offset,
                    text_cols,
                    &syntax_name,
                )?;
            } else if self.buffer.is_empty() && file_row == 0 {
                let gutter = self.format_gutter_line(0);
                self.draw_gutter_cell(stdout, &gutter)?;
            } else {
                let blank_gutter = " ".repeat(gutter_w);
                self.draw_gutter_cell(stdout, &blank_gutter)?;
            }

            if printed_cols < text_cols {
                queue!(stdout, Clear(ClearType::UntilNewLine))?;
            }
        }
        queue!(stdout, ResetColor)?;
        Ok(())
    }

    /// Draws the inverted or custom-themed status bar.
    fn draw_status_bar(
        &self,
        stdout: &mut std::io::Stdout,
        cols: u16,
        newline_after: bool,
    ) -> Result<()> {
        let status = self.format_status_bar(cols as usize);
        let has_custom_status_theme =
            self.config.theme.status_bg.is_some() || self.config.theme.status_fg.is_some();

        self.apply_editor_theme(stdout)?;
        if has_custom_status_theme {
            if let Some((r, g, b)) = self.config.theme.status_bg {
                queue!(stdout, SetBackgroundColor(Color::Rgb { r, g, b }))?;
            }
            if let Some((r, g, b)) = self.config.theme.status_fg {
                queue!(stdout, SetForegroundColor(Color::Rgb { r, g, b }))?;
            }
        } else {
            queue!(stdout, SetAttribute(Attribute::Reverse))?;
        }

        queue!(
            stdout,
            Print(status),
            ResetColor,
            SetAttribute(Attribute::Reset)
        )?;
        if newline_after {
            queue!(stdout, Print("\r\n"))?;
        }
        Ok(())
    }

    /// Draws the dedicated interactive prompt bar on the bottom terminal row below the status bar.
    fn draw_prompt_bar(&self, stdout: &mut std::io::Stdout, cols: u16) -> Result<()> {
        let prompt = self.format_prompt_bar(cols as usize);
        self.apply_editor_theme(stdout)?;
        queue!(
            stdout,
            Print(prompt),
            ResetColor,
            SetAttribute(Attribute::Reset)
        )?;
        Ok(())
    }

    fn dispatch_terminal_event(&mut self, ev: Event) -> bool {
        match ev {
            Event::Key(key) => {
                let (cols, rows) = Terminal::size().unwrap_or((80, 24));
                let (_, text_rows) = self.text_viewport(cols, rows);
                self.handle_key_event(key, text_rows);
                true
            }
            Event::Mouse(mouse) => {
                if matches!(mouse.kind, MouseEventKind::Moved | MouseEventKind::Up(_)) {
                    return false;
                }
                let (cols, rows) = Terminal::size().unwrap_or((80, 24));
                self.handle_mouse_event(mouse, cols, rows);
                true
            }
            Event::Paste(text) => {
                let (cols, rows) = Terminal::size().unwrap_or((80, 24));
                let (_, text_rows) = self.text_viewport(cols, rows);
                self.handle_paste_event(&text);
                self.snap_viewport_to_cursor(text_rows);
                true
            }
            Event::Resize(_, _) => true,
            _ => false,
        }
    }

    /// Blocks for the next terminal event, then drains any immediately queued input events
    /// (`poll(Duration::ZERO)`) before returning so rapid key repeats and mouse drags coalesce
    /// into a single frame redraw.
    fn process_keypress(&mut self) -> Result<()> {
        loop {
            let ev = event::read()?;
            if self.dispatch_terminal_event(ev) {
                break;
            }
        }
        while !self.should_quit && event::poll(Duration::ZERO)? {
            let ev = event::read()?;
            let _ = self.dispatch_terminal_event(ev);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_buffer(lines: &[&str]) -> Buffer {
        Buffer::from_lines(lines)
    }

    #[test]
    fn vertical_navigation_clamps_and_restores_desired_cx() {
        let buf = sample_buffer(&[
            "01234567890123456789", // len 20
            "short",                // len 5
            "0123456789012345",     // len 16
        ]);
        let mut editor = Editor::new(buf);

        editor.move_cursor(KeyCode::End, 24);
        assert_eq!((editor.cx, editor.cy, editor.desired_cx), (20, 0, 20));

        editor.move_cursor(KeyCode::Down, 24);
        assert_eq!((editor.cx, editor.cy, editor.desired_cx), (5, 1, 20));

        editor.move_cursor(KeyCode::Down, 24);
        assert_eq!((editor.cx, editor.cy, editor.desired_cx), (16, 2, 20));

        editor.move_cursor(KeyCode::Up, 24);
        assert_eq!((editor.cx, editor.cy, editor.desired_cx), (5, 1, 20));

        editor.move_cursor(KeyCode::Up, 24);
        assert_eq!((editor.cx, editor.cy, editor.desired_cx), (20, 0, 20));
    }

    #[test]
    fn horizontal_navigation_wraps_across_lines_and_updates_desired_cx() {
        let buf = sample_buffer(&["abc", "de"]);
        let mut editor = Editor::new(buf);

        editor.move_cursor(KeyCode::End, 24);
        assert_eq!((editor.cx, editor.cy), (3, 0));

        editor.move_cursor(KeyCode::Right, 24);
        assert_eq!((editor.cx, editor.cy, editor.desired_cx), (0, 1, 0));

        editor.move_cursor(KeyCode::Left, 24);
        assert_eq!((editor.cx, editor.cy, editor.desired_cx), (3, 0, 3));
    }

    #[test]
    fn viewport_scroll_updates_row_and_col_offsets() {
        let buf = sample_buffer(&[
            "0123456789abcdef",
            "line1",
            "line2",
            "line3",
            "line4",
            "line5",
        ]);
        let mut editor = Editor::new(buf);
        editor.cx = 12;
        editor.cy = 5;

        editor.scroll(10, 4);
        assert_eq!(editor.col_offset, 3);
        assert_eq!(editor.row_offset, 2);

        editor.cx = 1;
        editor.cy = 1;
        editor.scroll(10, 4);
        assert_eq!(editor.col_offset, 1);
        assert_eq!(editor.row_offset, 1);
    }

    #[test]
    fn page_up_and_page_down_clamp_to_buffer_bounds() {
        let buf = sample_buffer(&["l0", "l1", "l2", "l3", "l4", "l5"]);
        let mut editor = Editor::new(buf);

        editor.move_cursor(KeyCode::PageDown, 3);
        assert_eq!(editor.cy, 3);
        assert_eq!(editor.row_offset, 3);

        editor.move_cursor(KeyCode::PageDown, 3);
        assert_eq!(editor.cy, 5);
        assert_eq!(editor.cx, 2);

        editor.move_cursor(KeyCode::PageUp, 4);
        assert_eq!(editor.cy, 1);

        editor.move_cursor(KeyCode::PageUp, 4);
        assert_eq!(editor.cy, 0);
        assert_eq!(editor.cx, 0);

        // On a 1-line buffer, PageDown jumps to end of line and PageUp jumps to start of line
        let mut one_line = Editor::new(sample_buffer(&["hello world"]));
        one_line.cx = 3;
        one_line.move_cursor(KeyCode::PageDown, 10);
        assert_eq!((one_line.cx, one_line.cy), (11, 0));
        one_line.move_cursor(KeyCode::PageUp, 10);
        assert_eq!((one_line.cx, one_line.cy), (0, 0));

        // Alt+W toggles soft_wrap and wraps cursor/scroll calculations
        assert!(!one_line.soft_wrap);
        one_line.handle_key_event(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::ALT), 10);
        assert!(one_line.soft_wrap);
        assert_eq!(one_line.wrapped_row_height(0, 5), 3);
    }

    #[test]
    fn dirty_quit_requires_two_consecutive_ctrl_q_presses() {
        let mut editor = Editor::new(Buffer::new());
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE), 24);
        assert!(editor.buffer.dirty);

        editor.handle_key_event(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL), 24);
        assert!(!editor.should_quit);
        assert!(editor.quit_confirm_pending);

        // Any intervening key resets the quit confirmation state and clears the warning message
        editor.handle_key_event(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE), 24);
        assert!(!editor.quit_confirm_pending);
        assert_eq!(editor.status_message, None);

        editor.handle_key_event(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL), 24);
        assert!(!editor.should_quit);

        editor.handle_key_event(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL), 24);
        assert!(editor.should_quit);
    }

    #[test]
    fn unimodal_editing_and_unnamed_save_prompt_flow() {
        let mut editor = Editor::new(Buffer::new());
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE), 24);
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE), 24);
        editor.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), 24);
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE), 24);

        assert_eq!(editor.buffer.len(), 2);
        assert_eq!(editor.buffer.contents(), "hi\n!");
        assert_eq!((editor.cx, editor.cy), (1, 1));

        // Pressing Ctrl+S on an unnamed buffer opens the SaveAs prompt
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL), 24);
        assert_eq!(
            editor.prompt,
            PromptState::SaveAs {
                input: String::new()
            }
        );

        editor.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), 24);
        assert_eq!(editor.prompt, PromptState::None);
    }

    #[test]
    fn gutter_width_and_cursor_screen_coordinates_scale_with_line_count() {
        let mut lines = Vec::new();
        for i in 0..9 {
            lines.push(format!("line {i}"));
        }
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let mut editor = Editor::new(Buffer::from_lines(&refs));
        assert_eq!(editor.gutter_width(), 5);
        assert_eq!(editor.format_gutter_line(0), " 1 │ ");

        let mut hundred_lines = Vec::new();
        for i in 0..100 {
            hundred_lines.push(format!("line {i}"));
        }
        let hundred_refs: Vec<&str> = hundred_lines.iter().map(String::as_str).collect();
        editor = Editor::new(Buffer::from_lines(&hundred_refs));
        assert_eq!(editor.gutter_width(), 7);
        assert_eq!(editor.format_gutter_line(0), "   1 │ ");
        assert_eq!(editor.format_gutter_line(99), " 100 │ ");

        editor.cx = 8;
        editor.cy = 12;
        editor.col_offset = 3;
        editor.row_offset = 5;
        // Top tab bar reserves screen row 0, so text rows begin at screen row 1
        assert_eq!(editor.cursor_screen_position(), (7 + (8 - 3), 1 + (12 - 5)));
    }

    #[test]
    fn status_bar_formats_left_and_right_sections_to_exact_width() {
        let mut buf = Buffer::from_lines(&["first", "second"]);
        buf.filename = Some("notes.rs".to_string());
        buf.dirty = true;
        let mut editor = Editor::new(buf);
        editor.cx = 3;
        editor.cy = 1;

        let bar = editor.format_status_bar(60);
        assert_eq!(bar.chars().count(), 60);
        assert!(bar.starts_with(" notes.rs[+] │ Rust"));
        assert!(bar.ends_with("LF │ Ln 2, Col 4 │ 2 lines "));
    }

    #[test]
    fn undo_and_redo_actions_work_via_key_events() {
        let mut editor = Editor::new(Buffer::from_lines(&["hello"]));
        editor.move_cursor(KeyCode::End, 24);
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE), 24);
        assert_eq!(editor.buffer.contents(), "hello!");
        assert_eq!(editor.cx, 6);

        // Ctrl+Z -> Undo
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL), 24);
        assert_eq!(editor.buffer.contents(), "hello");
        assert_eq!(editor.cx, 5);

        // Ctrl+Y -> Redo
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL), 24);
        assert_eq!(editor.buffer.contents(), "hello!");
        assert_eq!(editor.cx, 6);
    }

    #[test]
    fn find_prompt_jumps_between_matches_and_esc_restores_cursor() {
        let mut editor = Editor::new(Buffer::from_lines(&[
            "first target here",
            "second target there",
        ]));
        editor.cx = 2;
        editor.cy = 0;

        // Open search with Ctrl+F
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL), 24);
        for ch in "target".chars() {
            editor.handle_key_event(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE), 24);
        }
        assert_eq!((editor.cx, editor.cy), (6, 0));

        // Advance to next match with Down
        editor.handle_key_event(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), 24);
        assert_eq!((editor.cx, editor.cy), (7, 1));

        // Move back to previous match with Up
        editor.handle_key_event(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), 24);
        assert_eq!((editor.cx, editor.cy), (6, 0));

        // Esc cancels and restores original (2, 0) cursor position
        editor.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), 24);
        assert_eq!(editor.prompt, PromptState::None);
        assert_eq!((editor.cx, editor.cy), (2, 0));
    }

    #[test]
    fn tab_insertion_and_visual_cursor_align_with_expanded_tab_stops() {
        let mut editor = Editor::new(Buffer::with_filename("Makefile"));
        editor.handle_key_event(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), 24);
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE), 24);

        // Makefile uses hard tabs (expand_tabs = false): stores raw '\t' + 'x', renders 4 spaces + 'x'
        assert_eq!(editor.buffer.contents(), "\tx");
        assert_eq!(editor.buffer.get_row(0).unwrap().render, "    x");
        assert_eq!(editor.cx, 2);
        assert_eq!(editor.visual_cx(), 5);
        // Gutter width for 1 line is 5 (" 1 │ "), and top tab bar reserves screen row 0 -> (5 + 5, 1) = (10, 1)
        assert_eq!(editor.cursor_screen_position(), (10, 1));

        // YAML file defaults to 2-space soft tabs (expand_tabs = true, tab_width = 2)
        let mut yaml_editor = Editor::new(Buffer::with_filename("config.yaml"));
        yaml_editor.handle_key_event(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), 24);
        yaml_editor.handle_key_event(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE), 24);
        assert_eq!(yaml_editor.buffer.contents(), "  k");
        assert_eq!(yaml_editor.cx, 3);
    }

    #[test]
    fn find_prompt_enter_accepts_match_and_non_matching_char_resets_cursor() {
        let mut editor = Editor::new(Buffer::from_lines(&[
            "first target here",
            "second target there",
        ]));
        editor.cx = 0;
        editor.cy = 0;

        editor.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL), 24);
        for ch in "target".chars() {
            editor.handle_key_event(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE), 24);
        }
        assert_eq!((editor.cx, editor.cy), (6, 0));

        // Typing a non-matching character resets cursor back to saved position (0, 0)
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::NONE), 24);
        assert_eq!((editor.cx, editor.cy), (0, 0));

        // Backspace restores the match for "target" at (6, 0)
        editor.handle_key_event(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE), 24);
        assert_eq!((editor.cx, editor.cy), (6, 0));

        // Pressing Enter exits Search prompt while keeping cursor at the matched position
        editor.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), 24);
        assert_eq!(editor.prompt, PromptState::None);
        assert_eq!((editor.cx, editor.cy), (6, 0));

        // Reopening search restores the previous query ("target"), and Ctrl+U clears the search buffer
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL), 24);
        assert!(editor.format_prompt_bar(30).contains("Search [aa]: target"));
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL), 24);
        assert!(
            editor
                .format_prompt_bar(30)
                .starts_with(" Search [aa]:      ")
        );
    }

    #[test]
    fn key_release_events_are_ignored() {
        let mut editor = Editor::new(Buffer::new());
        let release_event = KeyEvent::new_with_kind(
            KeyCode::Char('a'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        );
        editor.handle_key_event(release_event, 24);
        assert!(editor.buffer.is_empty());
    }

    #[test]
    fn vertical_navigation_aligns_visual_columns_across_tabs_and_spaces() {
        let buf = sample_buffer(&["\t\tfoo", "        bar"]);
        let mut editor = Editor::new(buf);
        // Move to 'f' on line 0: cx = 2, visual rx = 8
        editor.move_cursor(KeyCode::Right, 24);
        editor.move_cursor(KeyCode::Right, 24);
        assert_eq!((editor.cx, editor.visual_cx()), (2, 8));

        // Moving down to space-indented line lands on 'b' at cx = 8 (visual rx = 8)
        editor.move_cursor(KeyCode::Down, 24);
        assert_eq!((editor.cx, editor.visual_cx()), (8, 8));

        // Moving back up returns to 'f' at cx = 2 (visual rx = 8)
        editor.move_cursor(KeyCode::Up, 24);
        assert_eq!((editor.cx, editor.visual_cx()), (2, 8));
    }

    #[test]
    fn save_as_prompt_positions_cursor_on_status_bar() {
        let mut editor = Editor::new(Buffer::new());
        editor.trigger_save();
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE), 24);
        // " Save as: a" has display width 11, placed on bottom row (24 - 1 = 23)
        assert_eq!(editor.active_cursor_screen_position(80, 24), (11, 23));
    }

    #[test]
    fn prompt_bar_renders_below_status_bar_and_preserves_long_search_tail() {
        let mut buf = Buffer::from_lines(&["hello"]);
        buf.filename = Some("notes.rs".to_string());
        let mut editor = Editor::new(buf);
        // Tab bar (1) + status bar (1) + always-visible prompt/message bar (1) = 3 reserved rows -> 21 text rows
        assert_eq!(editor.text_viewport(80, 24), (75, 21));
        assert_eq!(editor.format_prompt_bar(10), "          ");

        editor.status_message = Some("Wrote 5 bytes to notes.rs".to_string());
        assert!(
            editor
                .format_prompt_bar(40)
                .starts_with(" Wrote 5 bytes to notes.rs")
        );

        editor.trigger_find();
        assert_eq!(editor.text_viewport(80, 24), (75, 21));

        for ch in "very_long_search_query_tail".chars() {
            editor.handle_key_event(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE), 21);
        }

        // Status bar keeps file name and line count intact while searching
        let status = editor.format_status_bar(50);
        assert_eq!(status.chars().count(), 50);
        assert!(status.starts_with(" notes.rs │ Rust"));
        assert!(status.ends_with("LF │ Ln 1, Col 1 │ 1 lines "));

        // Dedicated prompt bar below the status bar shows the search query tail on narrow terminals
        let prompt = editor.format_prompt_bar(30);
        assert_eq!(prompt.chars().count(), 30);
        assert!(prompt.ends_with("very_long_search_query_tail"));

        // Pressing Ctrl+Q while in search mode exits search mode first; pressing Ctrl+Q again quits
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL), 21);
        assert!(!editor.has_prompt_bar());
        assert!(!editor.should_quit);
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL), 21);
        assert!(editor.should_quit);
    }

    #[test]
    fn find_prompt_defaults_to_case_insensitive_and_alt_c_toggles_case_sensitivity() {
        let mut editor = Editor::new(Buffer::from_lines(&["first TARGET here", "second target"]));
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL), 24);
        for ch in "target".chars() {
            editor.handle_key_event(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE), 24);
        }
        // Case-insensitive by default: matches "TARGET" on line 0 at cx = 6
        assert_eq!((editor.cx, editor.cy), (6, 0));

        // Pressing Alt+C enables case-sensitive mode, jumping to lowercase "target" on line 1 at cx = 7
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::ALT), 24);
        assert_eq!((editor.cx, editor.cy), (7, 1));

        // Pressing Alt+C again returns to case-insensitive mode, matching line 0 at cx = 6
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::ALT), 24);
        assert_eq!((editor.cx, editor.cy), (6, 0));
    }

    #[test]
    fn ctrl_d_duplicates_line_and_ctrl_shift_d_deletes_line() {
        let mut editor = Editor::new(Buffer::from_lines(&["line one", "line two", "line three"]));
        editor.move_cursor(KeyCode::Down, 24);
        editor.move_cursor(KeyCode::End, 24);
        assert_eq!((editor.cx, editor.cy), (8, 1));

        // Ctrl+D duplicates "line two" onto row 2 and moves cursor to row 2
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL), 24);
        assert_eq!(
            editor.buffer.contents(),
            "line one\nline two\nline two\nline three"
        );
        assert_eq!((editor.cx, editor.cy), (8, 2));

        // Ctrl+Shift+D deletes the duplicated "line two"
        editor.handle_key_event(
            KeyEvent::new(
                KeyCode::Char('D'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            ),
            24,
        );
        assert_eq!(editor.buffer.contents(), "line one\nline two\nline three");
        assert_eq!((editor.cx, editor.cy), (8, 2));

        // Ctrl+Z restores the deleted line
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL), 24);
        assert_eq!(
            editor.buffer.contents(),
            "line one\nline two\nline two\nline three"
        );
        assert_eq!((editor.cx, editor.cy), (8, 2));
    }

    #[test]
    fn shift_enter_and_ctrl_shift_enter_insert_indented_lines_below_and_above() {
        let mut editor = Editor::new(Buffer::from_lines(&["    fn main() {", "    }"]));
        // Place cursor in the middle of line 0 ("    fn| main() {")
        editor.cx = 6;
        editor.cy = 0;

        editor.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT), 24);
        assert_eq!(editor.buffer.len(), 3);
        assert_eq!(editor.buffer.get_row(0).unwrap().text(), "    fn main() {");
        assert_eq!(editor.buffer.get_row(1).unwrap().text(), "    ");
        assert_eq!(editor.buffer.get_row(2).unwrap().text(), "    }");
        assert_eq!((editor.cx, editor.cy), (4, 1));

        // Move to closing brace line ("    }") and insert line above with Ctrl+Shift+Enter
        editor.cy = 2;
        editor.cx = 5;
        editor.handle_key_event(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL | KeyModifiers::SHIFT),
            24,
        );
        assert_eq!(editor.buffer.len(), 4);
        assert_eq!(editor.buffer.get_row(2).unwrap().text(), "    ");
        assert_eq!(editor.buffer.get_row(3).unwrap().text(), "    }");
        assert_eq!((editor.cx, editor.cy), (4, 2));
    }

    #[test]
    fn auto_indent_unindent_smart_home_word_ops_and_goto_line_work() {
        let mut editor = Editor::new(Buffer::from_lines(&[
            "    let alpha_beta = 42;",
            "second line",
            "third line",
        ]));
        editor.cx = 10;
        editor.cy = 0;

        // Smart Home: first press jumps to first non-whitespace char (cx = 4), second press jumps to 0
        editor.handle_key_event(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE), 24);
        assert_eq!(editor.cx, 4);
        editor.handle_key_event(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE), 24);
        assert_eq!(editor.cx, 0);
        editor.handle_key_event(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE), 24);
        assert_eq!(editor.cx, 4);

        // Word Right jumps past "let" to cx = 7, then past " alpha_beta" to cx = 18
        editor.handle_key_event(KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL), 24);
        assert_eq!(editor.cx, 7);
        editor.handle_key_event(KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL), 24);
        assert_eq!(editor.cx, 18);

        // Delete Word Left deletes "alpha_beta" back to cx = 8
        editor.handle_key_event(KeyEvent::new(KeyCode::Backspace, KeyModifiers::CONTROL), 24);
        assert_eq!(editor.cx, 8);
        assert_eq!(editor.buffer.get_row(0).unwrap().text(), "    let  = 42;");

        // Shift+Tab (BackTab) unindents line 0 by 4 spaces
        editor.handle_key_event(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT), 24);
        assert_eq!(editor.buffer.get_row(0).unwrap().text(), "let  = 42;");
        assert_eq!(editor.cx, 4);

        // Ctrl+G opens GotoLine prompt; typing "3" + Enter jumps to line 3 (cy = 2)
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL), 24);
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE), 24);
        editor.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), 24);
        assert_eq!(editor.cy, 2);
    }

    #[test]
    fn auto_pairs_inserts_skips_over_backspaces_and_respects_quote_context() {
        let mut editor = Editor::new(Buffer::new());

        // Typing '(' inserts "()" and places cursor at cx = 1
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('('), KeyModifiers::NONE), 24);
        assert_eq!(editor.buffer.contents(), "()");
        assert_eq!(editor.cx, 1);

        // Typing ')' skips over existing ')' without inserting a duplicate
        editor.handle_key_event(KeyEvent::new(KeyCode::Char(')'), KeyModifiers::NONE), 24);
        assert_eq!(editor.buffer.contents(), "()");
        assert_eq!(editor.cx, 2);

        // Move back inside "()" and press Backspace -> deletes both '(' and ')'
        editor.handle_key_event(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE), 24);
        assert_eq!(editor.cx, 1);
        editor.handle_key_event(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE), 24);
        assert!(editor.buffer.is_empty());
        assert_eq!(editor.cx, 0);

        // Quote context awareness: typing "don't" does not auto-close the apostrophe after 'n'
        for ch in "don't".chars() {
            editor.handle_key_event(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE), 24);
        }
        assert_eq!(editor.buffer.contents(), "don't");

        // Angle-bracket auto-pairs: "Vec<usize>" auto-closes '<' after 'c' and skips over '>'
        let mut rust_ed = Editor::new(Buffer::with_filename("main.rs"));
        for ch in "Vec<usize>".chars() {
            rust_ed.handle_key_event(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE), 24);
        }
        assert_eq!(rust_ed.buffer.contents(), "Vec<usize>");

        // Multi-level JSON bracket newline expansion (`{|}` -> 3 lines with extra indent layer)
        let mut json_ed = Editor::new(Buffer::with_filename("data.json"));
        json_ed.handle_key_event(KeyEvent::new(KeyCode::Char('{'), KeyModifiers::NONE), 24);
        json_ed.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), 24);
        for ch in "\"nested\": {".chars() {
            json_ed.handle_key_event(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE), 24);
        }
        json_ed.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), 24);
        assert_eq!(
            json_ed.buffer.contents(),
            "{\n  \"nested\": {\n    \n  }\n}"
        );
        assert_eq!((json_ed.cx, json_ed.cy), (4, 2));
    }

    #[test]
    fn action_chaining_executes_save_and_quit_or_aborts_when_prompt_opens() {
        let cfg = Config::from_toml_str(
            r#"
[keys]
"ctrl+shift+q" = ["save", "quit"]
"#,
        )
        .unwrap();

        // Unnamed dirty buffer: Save opens SaveAs prompt and aborts the chained Quit
        let mut unnamed_editor = Editor::with_config(Buffer::from_lines(&["unsaved"]), cfg.clone());
        unnamed_editor.buffer.dirty = true;
        unnamed_editor.handle_key_event(
            KeyEvent::new(
                KeyCode::Char('Q'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            ),
            24,
        );
        assert!(!unnamed_editor.should_quit);
        assert_eq!(
            unnamed_editor.prompt,
            PromptState::SaveAs {
                input: String::new()
            }
        );

        // Named dirty buffer: Save succeeds and chained Quit immediately exits
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("omo_chain_save_quit_{nanos}.txt"));
        let path_str = path.to_string_lossy().to_string();

        let mut named_buf = Buffer::from_lines(&["saved content"]);
        named_buf.filename = Some(path_str.clone());
        named_buf.dirty = true;
        let mut named_editor = Editor::with_config(named_buf, cfg);
        named_editor.handle_key_event(
            KeyEvent::new(
                KeyCode::Char('Q'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            ),
            24,
        );
        assert!(named_editor.should_quit);
        assert!(!named_editor.buffer.dirty);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "saved content\n");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn alt_up_and_alt_down_move_current_line_and_permission_denied_prompts_sudo() {
        let mut editor = Editor::new(Buffer::from_lines(&["line 1", "line 2", "line 3"]));
        editor.handle_key_event(KeyEvent::new(KeyCode::Down, KeyModifiers::ALT), 24);
        assert_eq!(editor.buffer.contents(), "line 2\nline 1\nline 3");
        assert_eq!(editor.cy, 1);

        editor.handle_key_event(KeyEvent::new(KeyCode::Up, KeyModifiers::ALT), 24);
        assert_eq!(editor.buffer.contents(), "line 1\nline 2\nline 3");
        assert_eq!(editor.cy, 0);

        // Simulate PermissionDenied on save -> transitions to ConfirmSudoSave prompt
        let perm_err = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        assert!(!editor.handle_save_result("/etc/hosts", Err(perm_err.into())));
        assert_eq!(
            editor.prompt,
            PromptState::ConfirmSudoSave {
                path: "/etc/hosts".to_string()
            }
        );

        // Pressing 'n' cancels the sudo save prompt cleanly
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE), 24);
        assert_eq!(editor.prompt, PromptState::None);
    }

    #[test]
    fn shift_navigation_and_ctrl_a_create_selection_and_typing_replaces_atomically() {
        let mut editor = Editor::new(Buffer::from_lines(&["hello world", "second line"]));

        // Shift+Ctrl+Right selects "hello"
        editor.handle_key_event(
            KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL | KeyModifiers::SHIFT),
            24,
        );
        assert_eq!(
            editor.selection,
            Some(Selection::new(Position::new(0, 0), Position::new(0, 5)))
        );

        // Unshifted Right collapses selection
        editor.handle_key_event(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE), 24);
        assert_eq!(editor.selection, None);

        // Ctrl+A selects the entire buffer
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL), 24);
        assert_eq!(
            editor.selection,
            Some(Selection::new(Position::new(0, 0), Position::new(1, 11)))
        );

        // Typing 'X' replaces the entire selection in a single undo step
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE), 24);
        assert_eq!(editor.buffer.contents(), "X");
        assert_eq!(editor.selection, None);

        // Single Ctrl+Z restores the full multi-line buffer
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL), 24);
        assert_eq!(editor.buffer.contents(), "hello world\nsecond line");
    }

    #[test]
    fn copy_cut_paste_and_block_tab_indentation_work_with_selections() {
        let mut editor = Editor::new(Buffer::from_lines(&["first", "second", "third"]));

        // With no selection, Ctrl+C copies the current line ("first\n")
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL), 24);
        assert_eq!(editor.clipboard.get_text(), "first\n");

        // Select lines 0 and 1 with Shift+Down and Shift+End, then press Tab to block-indent
        editor.handle_key_event(KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT), 24);
        editor.handle_key_event(KeyEvent::new(KeyCode::End, KeyModifiers::SHIFT), 24);
        editor.handle_key_event(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE), 24);
        assert_eq!(editor.buffer.contents(), "    first\n    second\nthird");

        // Shift+Tab block-unindents both selected lines
        editor.handle_key_event(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT), 24);
        assert_eq!(editor.buffer.contents(), "first\nsecond\nthird");

        // Cut the selection ("first\nsecond") with Ctrl+X and paste at the end with Ctrl+V
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL), 24);
        assert_eq!(editor.buffer.contents(), "\nthird");
        editor.handle_key_event(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), 24);
        editor.handle_key_event(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), 24);
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL), 24);
        assert_eq!(editor.buffer.contents(), "\nthirdfirst\nsecond");
    }

    #[test]
    fn mouse_click_drag_gutter_clamping_and_multi_click_selection() {
        let mut editor = Editor::new(Buffer::from_lines(&["hello world", "second line"]));
        // Gutter width for 2 lines is 5 (" 1 │ ")
        assert_eq!(editor.gutter_width(), 5);

        // Clicking inside the gutter (column 1, screen row 2 -> buffer row 1) clamps to cx = 0 on row 1
        editor.handle_mouse_event(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 1,
                row: 2,
                modifiers: KeyModifiers::NONE,
            },
            80,
            24,
        );
        assert_eq!((editor.cx, editor.cy), (0, 1));

        // Single click at screen column 5 + 2 = 7 on screen row 1 (buffer row 0, "he|llo world"), then double-click selects "hello", triple-click selects entire line
        let click_row0 = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 7,
            row: 1,
            modifiers: KeyModifiers::NONE,
        };
        editor.handle_mouse_event(click_row0, 80, 24);
        assert_eq!((editor.cx, editor.cy), (2, 0));
        assert_eq!(editor.selection, None);

        editor.handle_mouse_event(click_row0, 80, 24);
        assert_eq!(
            editor.selection,
            Some(Selection::new(Position::new(0, 0), Position::new(0, 5)))
        );

        editor.handle_mouse_event(click_row0, 80, 24);
        assert_eq!(
            editor.selection,
            Some(Selection::new(Position::new(0, 0), Position::new(0, 11)))
        );

        // Dragging from (0, 2) into the gutter on screen row 2 (buffer row 1) clamps end.col to 0
        editor.last_click = None;
        editor.handle_mouse_event(click_row0, 80, 24);
        editor.handle_mouse_event(
            MouseEvent {
                kind: MouseEventKind::Drag(MouseButton::Left),
                column: 0,
                row: 2,
                modifiers: KeyModifiers::NONE,
            },
            80,
            24,
        );
        assert_eq!(
            editor.selection,
            Some(Selection::new(Position::new(0, 2), Position::new(1, 0)))
        );
    }

    #[test]
    fn mouse_wheel_scrolls_viewport_without_moving_cursor_or_clearing_selection_and_snaps_back() {
        let mut lines = Vec::new();
        for i in 0..20 {
            lines.push(format!("line {i}"));
        }
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let mut editor = Editor::new(Buffer::from_lines(&refs));

        // Select "line" on row 0
        editor.handle_key_event(
            KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL | KeyModifiers::SHIFT),
            5,
        );
        let original_selection = editor.selection;
        assert_eq!((editor.cx, editor.cy, editor.row_offset), (4, 0, 0));
        assert!(editor.is_cursor_visible(5));

        // Scroll down with mouse wheel twice (6 rows total): row_offset becomes 6, cursor stays at (4, 0) and selection is preserved
        for _ in 0..2 {
            editor.handle_mouse_event(
                MouseEvent {
                    kind: MouseEventKind::ScrollDown,
                    column: 5,
                    row: 2,
                    modifiers: KeyModifiers::NONE,
                },
                80,
                6,
            );
        }
        assert_eq!(editor.row_offset, 6);
        assert_eq!((editor.cx, editor.cy), (4, 0));
        assert_eq!(editor.selection, original_selection);
        assert!(!editor.is_cursor_visible(5));

        // Pressing Right arrow collapses selection, moves cursor to (5, 0), and snaps row_offset back to 0
        editor.handle_key_event(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE), 5);
        assert_eq!((editor.cx, editor.cy, editor.row_offset), (5, 0, 0));
        assert!(editor.is_cursor_visible(5));

        // Horizontal wheel scroll moves col_offset and respects invert_horizontal_scroll and Alt+Scroll
        let mut h_editor = Editor::new(Buffer::from_lines(&["012345678901234567890123456789"]));
        h_editor.handle_mouse_event(
            MouseEvent {
                kind: MouseEventKind::ScrollRight,
                column: 5,
                row: 1,
                modifiers: KeyModifiers::NONE,
            },
            80,
            24,
        );
        assert_eq!(h_editor.col_offset, 6);
        h_editor.handle_mouse_event(
            MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: 5,
                row: 1,
                modifiers: KeyModifiers::ALT,
            },
            80,
            24,
        );
        assert_eq!(h_editor.col_offset, 12);
        h_editor.config.invert_horizontal_scroll = true;
        h_editor.handle_mouse_event(
            MouseEvent {
                kind: MouseEventKind::ScrollRight,
                column: 5,
                row: 1,
                modifiers: KeyModifiers::NONE,
            },
            80,
            24,
        );
        assert_eq!(h_editor.col_offset, 6);

        // Soft wrap keeps whole words intact across wrapped segments
        let wrap_row = crate::buffer::Row::from("hello world");
        assert_eq!(wrap_row.wrap_segments(8), vec![(0, 6), (6, 11)]);
    }

    #[test]
    fn bracketed_paste_normalizes_crlf_and_inserts_without_auto_pairs_in_single_undo() {
        let mut editor = Editor::new(Buffer::from_lines(&["    start"]));
        editor.move_cursor(KeyCode::End, 24);

        editor.handle_paste_event("(\r\nnext_line");
        assert_eq!(editor.buffer.contents(), "    start(\nnext_line");

        // Single Ctrl+Z reverts the entire multi-line paste
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL), 24);
        assert_eq!(editor.buffer.contents(), "    start");
    }

    #[test]
    fn ui_four_zone_viewport_welcome_popup_and_help_overlay() {
        // Unnamed empty buffer starts with show_welcome = true
        let mut editor = Editor::new(Buffer::new());
        assert!(editor.show_welcome);
        assert!(!editor.show_help);
        assert_eq!(editor.text_viewport(80, 24), (75, 21));
        assert!(editor.format_tab_line(30).starts_with(" [No Name] │"));
        let welcome_box = editor.format_welcome_box();
        assert!(!welcome_box.is_empty());
        let welcome_w = str_display_width(&welcome_box[0]);
        assert!(
            welcome_box
                .iter()
                .all(|l| str_display_width(l) == welcome_w)
        );
        assert_eq!(editor.config.theme.background, None);
        assert_eq!(editor.config.theme.gutter_bg, None);

        let light_cfg = Config {
            syntax_theme: "light".to_string(),
            ..Config::default()
        };
        let light_editor = Editor::with_config(Buffer::new(), light_cfg);
        assert_eq!(light_editor.config.theme.background, None);
        assert_eq!(light_editor.config.theme.foreground, Some((8, 8, 8)));
        assert_eq!(
            light_editor.config.theme.selection_bg,
            Some((166, 210, 255))
        );

        // First printable key dismisses welcome popup and inserts the character immediately
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE), 22);
        assert!(!editor.show_welcome);
        assert_eq!(editor.buffer.contents(), "a");

        // F1 opens the help overlay; typing while help is open does not mutate the buffer, and Esc closes help
        editor.handle_key_event(KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE), 22);
        assert!(editor.show_help);
        let help_box = editor.format_help_box();
        assert!(!help_box.is_empty());
        let help_w = str_display_width(&help_box[0]);
        assert!(help_box.iter().all(|l| str_display_width(l) == help_w));
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE), 22);
        assert_eq!(editor.buffer.contents(), "a");
        editor.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), 22);
        assert!(!editor.show_help);

        // Ctrl+Q also closes the help overlay without quitting
        editor.handle_key_event(KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE), 22);
        assert!(editor.show_help);
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL), 22);
        assert!(!editor.show_help);
        assert!(!editor.should_quit);
    }

    #[test]
    fn cycle_case_switches_selection_between_lower_title_and_upper() {
        let mut editor = Editor::new(Buffer::from_lines(&["hello world"]));
        // Without a selection, Ctrl+U is a no-op
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL), 22);
        assert_eq!(editor.buffer.contents(), "hello world");
        assert!(!editor.buffer.dirty);

        // Select all ("hello world") and cycle: lower -> Title Case -> UPPERCASE -> lower
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL), 22);
        editor.handle_key_event(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL), 22);
        assert_eq!(editor.buffer.contents(), "Hello World");
        assert!(editor.active_selection().is_some());

        editor.handle_key_event(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL), 22);
        assert_eq!(editor.buffer.contents(), "HELLO WORLD");
        assert!(editor.active_selection().is_some());

        editor.handle_key_event(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::ALT), 22);
        assert_eq!(editor.buffer.contents(), "hello world");
        assert!(!editor.buffer.dirty);

        // Mixed-case ("hElLo wOrLd") transitions directly to UPPERCASE
        let mut mixed_editor = Editor::new(Buffer::from_lines(&["hElLo wOrLd"]));
        mixed_editor.handle_key_event(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL), 22);
        mixed_editor.handle_key_event(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL), 22);
        assert_eq!(mixed_editor.buffer.contents(), "HELLO WORLD");

        // High-contrast theme ("contrast") and AltGr (CONTROL | ALT + symbol/Unicode) support
        let contrast_cfg = Config {
            syntax_theme: "contrast".to_string(),
            ..Config::default()
        };
        let mut contrast_editor = Editor::with_config(Buffer::new(), contrast_cfg);
        assert!(contrast_editor.highlighter.is_contrast());
        assert_eq!(
            contrast_editor.config.theme.foreground,
            Some((255, 255, 255))
        );
        contrast_editor.handle_key_event(
            KeyEvent::new(
                KeyCode::Char('€'),
                KeyModifiers::CONTROL | KeyModifiers::ALT,
            ),
            22,
        );
        assert_eq!(contrast_editor.buffer.contents(), "€");
    }
}
