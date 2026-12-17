use std::ops::Range;

/// 0-based `(line, utf8_byte_col)` position in a multi-line code buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct TextPos {
    pub line: usize,
    pub col: usize,
}

impl TextPos {
    pub const fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditSnapshot {
    pub lines: Vec<String>,
    pub anchor: TextPos,
    pub cursor: TextPos,
}

/// Visual selection info for a single line (raw UTF-8 byte range + whether selection continues past EOL).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineSelection {
    pub range: Range<usize>,
    pub extends_eol: bool,
}

/// Read-only selection state for left-pane / Log diff copy support.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadOnlySelection {
    pub is_right: bool,
    pub anchor: TextPos,
    pub head: TextPos,
    pub dragging: bool,
}

impl ReadOnlySelection {
    pub fn ordered(&self) -> (TextPos, TextPos) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn extract_text(&self, full_text: &str) -> String {
        if self.is_empty() {
            return String::new();
        }
        let lines: Vec<&str> = if full_text.is_empty() {
            vec![""]
        } else {
            full_text
                .split('\n')
                .map(|l| l.strip_suffix('\r').unwrap_or(l))
                .collect()
        };
        let (start, end) = self.ordered();
        extract_text_from_slices(&lines, start, end)
    }
}

/// IDE-grade multi-line text buffer backing live right-pane editing in Gitty.
#[derive(Clone, Debug)]
pub struct CodeEditorBuffer {
    pub lines: Vec<String>,
    pub trailing_newline: bool,
    pub uses_crlf: bool,
    pub original_text: String,
    pub anchor: TextPos,
    pub cursor: TextPos,
    pub preferred_char_col: Option<usize>,
    pub dragging: bool,
    pub undo_stack: Vec<EditSnapshot>,
    pub redo_stack: Vec<EditSnapshot>,
    pub marked_range: Option<(usize, Range<usize>)>,
}

impl CodeEditorBuffer {
    pub fn from_text(text: &str) -> Self {
        let trailing_newline = text.ends_with('\n');
        let uses_crlf = text.contains("\r\n");
        let normalized = text.replace("\r\n", "\n");
        let mut lines: Vec<String> = if normalized.is_empty() {
            vec![String::new()]
        } else {
            let trimmed = if trailing_newline {
                &normalized[..normalized.len().saturating_sub(1)]
            } else {
                normalized.as_str()
            };
            trimmed.split('\n').map(str::to_string).collect()
        };
        if lines.is_empty() {
            lines.push(String::new());
        }
        let original = Self::assemble_parts(&lines, trailing_newline, uses_crlf);
        Self {
            lines,
            trailing_newline,
            uses_crlf,
            original_text: original,
            anchor: TextPos::default(),
            cursor: TextPos::default(),
            preferred_char_col: None,
            dragging: false,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            marked_range: None,
        }
    }

    fn assemble_parts(lines: &[String], trailing_newline: bool, uses_crlf: bool) -> String {
        let eol = if uses_crlf { "\r\n" } else { "\n" };
        let mut out = lines.join(eol);
        if trailing_newline && (!out.is_empty() || lines.len() > 1) {
            out.push_str(eol);
        }
        out
    }

    pub fn assemble_text(&self) -> String {
        Self::assemble_parts(&self.lines, self.trailing_newline, self.uses_crlf)
    }

    pub fn is_dirty(&self) -> bool {
        self.assemble_text() != self.original_text
    }

    pub fn mark_saved(&mut self) {
        self.original_text = self.assemble_text();
    }

    pub fn clamp_pos(&self, pos: TextPos) -> TextPos {
        if self.lines.is_empty() {
            return TextPos::default();
        }
        let line = pos.line.min(self.lines.len() - 1);
        let col = snap_char_boundary(&self.lines[line], pos.col);
        TextPos::new(line, col)
    }

    pub fn ordered_selection(&self) -> (TextPos, TextPos) {
        let a = self.clamp_pos(self.anchor);
        let c = self.clamp_pos(self.cursor);
        if a <= c { (a, c) } else { (c, a) }
    }

    pub fn has_selection(&self) -> bool {
        self.clamp_pos(self.anchor) != self.clamp_pos(self.cursor)
    }

    pub fn selected_text(&self) -> String {
        if !self.has_selection() {
            return String::new();
        }
        let (start, end) = self.ordered_selection();
        let refs: Vec<&str> = self.lines.iter().map(String::as_str).collect();
        extract_text_from_slices(&refs, start, end)
    }

    /// Copy selected text; if nothing is selected, copy the entire current line (JetBrains UX).
    pub fn copy_text(&self) -> String {
        if self.has_selection() {
            self.selected_text()
        } else if let Some(line) = self.lines.get(self.cursor.line) {
            format!("{line}\n")
        } else {
            String::new()
        }
    }

    pub fn set_cursor(&mut self, pos: TextPos, extend_selection: bool) {
        let p = self.clamp_pos(pos);
        self.cursor = p;
        if !extend_selection {
            self.anchor = p;
        }
        self.preferred_char_col = None;
        self.marked_range = None;
    }

    pub fn select_all(&mut self) {
        let last_line = self.lines.len().saturating_sub(1);
        let last_col = self.lines.get(last_line).map_or(0, String::len);
        self.anchor = TextPos::new(0, 0);
        self.cursor = TextPos::new(last_line, last_col);
        self.preferred_char_col = None;
        self.marked_range = None;
    }

    pub fn select_word_at(&mut self, pos: TextPos) {
        let p = self.clamp_pos(pos);
        let line = &self.lines[p.line];
        let range = word_range_at(line, p.col);
        self.anchor = TextPos::new(p.line, range.start);
        self.cursor = TextPos::new(p.line, range.end);
        self.preferred_char_col = None;
        self.marked_range = None;
    }

    pub fn select_line_at(&mut self, line_idx: usize) {
        if self.lines.is_empty() {
            return;
        }
        let l = line_idx.min(self.lines.len() - 1);
        self.anchor = TextPos::new(l, 0);
        if l + 1 < self.lines.len() {
            self.cursor = TextPos::new(l + 1, 0);
        } else {
            self.cursor = TextPos::new(l, self.lines[l].len());
        }
        self.preferred_char_col = None;
        self.marked_range = None;
    }

    pub fn move_left(&mut self, extend: bool) {
        self.preferred_char_col = None;
        self.marked_range = None;
        if !extend && self.has_selection() {
            let (start, _) = self.ordered_selection();
            self.anchor = start;
            self.cursor = start;
            return;
        }
        let c = self.clamp_pos(self.cursor);
        let next = if c.col > 0 {
            TextPos::new(c.line, prev_char_boundary(&self.lines[c.line], c.col))
        } else if c.line > 0 {
            TextPos::new(c.line - 1, self.lines[c.line - 1].len())
        } else {
            c
        };
        self.cursor = next;
        if !extend {
            self.anchor = next;
        }
    }

    pub fn move_right(&mut self, extend: bool) {
        self.preferred_char_col = None;
        self.marked_range = None;
        if !extend && self.has_selection() {
            let (_, end) = self.ordered_selection();
            self.anchor = end;
            self.cursor = end;
            return;
        }
        let c = self.clamp_pos(self.cursor);
        let line_len = self.lines[c.line].len();
        let next = if c.col < line_len {
            TextPos::new(c.line, next_char_boundary(&self.lines[c.line], c.col))
        } else if c.line + 1 < self.lines.len() {
            TextPos::new(c.line + 1, 0)
        } else {
            c
        };
        self.cursor = next;
        if !extend {
            self.anchor = next;
        }
    }

    pub fn move_word_left(&mut self, extend: bool) {
        self.preferred_char_col = None;
        self.marked_range = None;
        let c = self.clamp_pos(self.cursor);
        let next = if c.col > 0 {
            TextPos::new(c.line, prev_word_boundary(&self.lines[c.line], c.col))
        } else if c.line > 0 {
            TextPos::new(c.line - 1, self.lines[c.line - 1].len())
        } else {
            c
        };
        self.cursor = next;
        if !extend {
            self.anchor = next;
        }
    }

    pub fn move_word_right(&mut self, extend: bool) {
        self.preferred_char_col = None;
        self.marked_range = None;
        let c = self.clamp_pos(self.cursor);
        let line = &self.lines[c.line];
        let next = if c.col < line.len() {
            TextPos::new(c.line, next_word_boundary(line, c.col))
        } else if c.line + 1 < self.lines.len() {
            TextPos::new(c.line + 1, 0)
        } else {
            c
        };
        self.cursor = next;
        if !extend {
            self.anchor = next;
        }
    }

    pub fn move_up(&mut self, extend: bool) {
        self.marked_range = None;
        let c = self.clamp_pos(self.cursor);
        let target_chars = *self
            .preferred_char_col
            .get_or_insert_with(|| self.lines[c.line][..c.col].chars().count());
        let next = if c.line > 0 {
            let nl = c.line - 1;
            let col = byte_index_for_char_col(&self.lines[nl], target_chars);
            TextPos::new(nl, col)
        } else {
            TextPos::new(0, 0)
        };
        self.cursor = next;
        if !extend {
            self.anchor = next;
        }
    }

    pub fn move_down(&mut self, extend: bool) {
        self.marked_range = None;
        let c = self.clamp_pos(self.cursor);
        let target_chars = *self
            .preferred_char_col
            .get_or_insert_with(|| self.lines[c.line][..c.col].chars().count());
        let next = if c.line + 1 < self.lines.len() {
            let nl = c.line + 1;
            let col = byte_index_for_char_col(&self.lines[nl], target_chars);
            TextPos::new(nl, col)
        } else {
            let last = self.lines.len() - 1;
            TextPos::new(last, self.lines[last].len())
        };
        self.cursor = next;
        if !extend {
            self.anchor = next;
        }
    }

    /// Smart Home (JetBrains style): toggles between first non-whitespace char and column 0.
    pub fn move_line_start_smart(&mut self, extend: bool) {
        self.preferred_char_col = None;
        self.marked_range = None;
        let c = self.clamp_pos(self.cursor);
        let line = &self.lines[c.line];
        let indent_end = line
            .char_indices()
            .find(|(_, ch)| !ch.is_whitespace())
            .map_or(0, |(idx, _)| idx);
        let col = if c.col == indent_end { 0 } else { indent_end };
        let next = TextPos::new(c.line, col);
        self.cursor = next;
        if !extend {
            self.anchor = next;
        }
    }

    pub fn move_line_end(&mut self, extend: bool) {
        self.preferred_char_col = None;
        self.marked_range = None;
        let c = self.clamp_pos(self.cursor);
        let next = TextPos::new(c.line, self.lines[c.line].len());
        self.cursor = next;
        if !extend {
            self.anchor = next;
        }
    }

    pub fn move_doc_start(&mut self, extend: bool) {
        self.preferred_char_col = None;
        self.marked_range = None;
        let next = TextPos::new(0, 0);
        self.cursor = next;
        if !extend {
            self.anchor = next;
        }
    }

    pub fn move_doc_end(&mut self, extend: bool) {
        self.preferred_char_col = None;
        self.marked_range = None;
        let last = self.lines.len().saturating_sub(1);
        let next = TextPos::new(last, self.lines[last].len());
        self.cursor = next;
        if !extend {
            self.anchor = next;
        }
    }

    fn push_undo_snapshot(&mut self) {
        if self.undo_stack.len() >= 120 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(EditSnapshot {
            lines: self.lines.clone(),
            anchor: self.anchor,
            cursor: self.cursor,
        });
        self.redo_stack.clear();
    }

    fn delete_range_internal(&mut self, start: TextPos, end: TextPos) {
        let start = self.clamp_pos(start);
        let end = self.clamp_pos(end);
        if start == end {
            return;
        }
        if start.line == end.line {
            self.lines[start.line].replace_range(start.col..end.col, "");
        } else {
            let suffix = self.lines[end.line][end.col..].to_string();
            self.lines[start.line].truncate(start.col);
            self.lines[start.line].push_str(&suffix);
            self.lines.drain((start.line + 1)..=end.line);
        }
        self.anchor = start;
        self.cursor = start;
    }

    pub fn insert_text(&mut self, raw_text: &str) {
        self.push_undo_snapshot();
        self.marked_range = None;
        self.preferred_char_col = None;
        let (start, end) = self.ordered_selection();
        if start != end {
            self.delete_range_internal(start, end);
        }
        let clean = raw_text.replace("\r\n", "\n").replace('\r', "\n");
        let pos = self.clamp_pos(self.cursor);
        let parts: Vec<&str> = clean.split('\n').collect();
        if parts.len() == 1 {
            self.lines[pos.line].insert_str(pos.col, parts[0]);
            let new_pos = TextPos::new(pos.line, pos.col + parts[0].len());
            self.anchor = new_pos;
            self.cursor = new_pos;
        } else {
            let suffix = self.lines[pos.line][pos.col..].to_string();
            self.lines[pos.line].truncate(pos.col);
            self.lines[pos.line].push_str(parts[0]);
            let last_idx = parts.len() - 1;
            let mut inserted = Vec::with_capacity(parts.len() - 1);
            for mid in &parts[1..last_idx] {
                inserted.push((*mid).to_string());
            }
            let last_prefix = parts[last_idx];
            let mut last_line = String::with_capacity(last_prefix.len() + suffix.len());
            last_line.push_str(last_prefix);
            last_line.push_str(&suffix);
            inserted.push(last_line);
            let new_line_idx = pos.line + inserted.len();
            let new_col = last_prefix.len();
            self.lines
                .splice((pos.line + 1)..(pos.line + 1), inserted);
            let new_pos = TextPos::new(new_line_idx, new_col);
            self.anchor = new_pos;
            self.cursor = new_pos;
        }
    }

    /// Enter key with JetBrains-style auto-indentation.
    pub fn insert_newline_auto_indent(&mut self) {
        self.push_undo_snapshot();
        self.marked_range = None;
        self.preferred_char_col = None;
        let (start, end) = self.ordered_selection();
        if start != end {
            self.delete_range_internal(start, end);
        }
        let pos = self.clamp_pos(self.cursor);
        let before = self.lines[pos.line][..pos.col].to_string();
        let after = self.lines[pos.line][pos.col..].to_string();

        let base_indent: String = before
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let trimmed_before = before.trim_end();
        let extra_indent = if trimmed_before.ends_with('{')
            || trimmed_before.ends_with('(')
            || trimmed_before.ends_with('[')
            || trimmed_before.ends_with(':')
        {
            "    "
        } else {
            ""
        };

        let mut next_line = String::with_capacity(base_indent.len() + extra_indent.len() + after.len());
        next_line.push_str(&base_indent);
        next_line.push_str(extra_indent);
        let new_col = next_line.len();
        next_line.push_str(after.trim_start_matches(' '));

        self.lines[pos.line] = before;
        self.lines.insert(pos.line + 1, next_line);
        let new_pos = TextPos::new(pos.line + 1, new_col);
        self.anchor = new_pos;
        self.cursor = new_pos;
    }

    pub fn indent_or_tab(&mut self) {
        let (start, end) = self.ordered_selection();
        if start.line != end.line {
            self.push_undo_snapshot();
            self.marked_range = None;
            let last_line = if end.col == 0 && end.line > start.line {
                end.line - 1
            } else {
                end.line
            };
            for line in self.lines[start.line..=last_line].iter_mut() {
                line.insert_str(0, "    ");
            }
            if self.anchor.line >= start.line && self.anchor.line <= last_line {
                self.anchor.col += 4;
            }
            if self.cursor.line >= start.line && self.cursor.line <= last_line {
                self.cursor.col += 4;
            }
            self.preferred_char_col = None;
        } else {
            self.insert_text("    ");
        }
    }

    pub fn unindent(&mut self) -> bool {
        let (start, end) = self.ordered_selection();
        let last_line = if end.col == 0 && end.line > start.line {
            end.line - 1
        } else {
            end.line
        };

        let any = self.lines[start.line..=last_line]
            .iter()
            .any(|line| line.starts_with(' ') || line.starts_with('\t'));
        if !any {
            return false;
        }

        self.push_undo_snapshot();
        self.marked_range = None;
        self.preferred_char_col = None;

        for l in start.line..=last_line {
            let removed = if self.lines[l].starts_with('\t') {
                self.lines[l].remove(0);
                1
            } else {
                let spaces = self.lines[l].bytes().take(4).take_while(|&b| b == b' ').count();
                self.lines[l].drain(..spaces);
                spaces
            };
            if self.anchor.line == l {
                self.anchor.col = self.anchor.col.saturating_sub(removed);
            }
            if self.cursor.line == l {
                self.cursor.col = self.cursor.col.saturating_sub(removed);
            }
        }
        true
    }

    pub fn delete_backward(&mut self) -> bool {
        self.marked_range = None;
        self.preferred_char_col = None;
        let (start, end) = self.ordered_selection();
        if start != end {
            self.push_undo_snapshot();
            self.delete_range_internal(start, end);
            return true;
        }
        let c = self.clamp_pos(self.cursor);
        if c.col > 0 {
            let prev = prev_char_boundary(&self.lines[c.line], c.col);
            self.push_undo_snapshot();
            self.lines[c.line].replace_range(prev..c.col, "");
            let np = TextPos::new(c.line, prev);
            self.anchor = np;
            self.cursor = np;
            true
        } else if c.line > 0 {
            self.push_undo_snapshot();
            let removed = self.lines.remove(c.line);
            let prev_len = self.lines[c.line - 1].len();
            self.lines[c.line - 1].push_str(&removed);
            let np = TextPos::new(c.line - 1, prev_len);
            self.anchor = np;
            self.cursor = np;
            true
        } else {
            false
        }
    }

    pub fn delete_word_backward(&mut self) -> bool {
        if self.has_selection() {
            return self.delete_backward();
        }
        let c = self.clamp_pos(self.cursor);
        if c.col == 0 {
            return self.delete_backward();
        }
        let prev = prev_word_boundary(&self.lines[c.line], c.col);
        self.push_undo_snapshot();
        self.marked_range = None;
        self.preferred_char_col = None;
        self.lines[c.line].replace_range(prev..c.col, "");
        let np = TextPos::new(c.line, prev);
        self.anchor = np;
        self.cursor = np;
        true
    }

    pub fn delete_to_line_start(&mut self) -> bool {
        if self.has_selection() {
            return self.delete_backward();
        }
        let c = self.clamp_pos(self.cursor);
        if c.col == 0 {
            return self.delete_backward();
        }
        self.push_undo_snapshot();
        self.marked_range = None;
        self.preferred_char_col = None;
        self.lines[c.line].replace_range(0..c.col, "");
        let np = TextPos::new(c.line, 0);
        self.anchor = np;
        self.cursor = np;
        true
    }

    pub fn delete_forward(&mut self) -> bool {
        self.marked_range = None;
        self.preferred_char_col = None;
        let (start, end) = self.ordered_selection();
        if start != end {
            self.push_undo_snapshot();
            self.delete_range_internal(start, end);
            return true;
        }
        let c = self.clamp_pos(self.cursor);
        let len = self.lines[c.line].len();
        if c.col < len {
            let next = next_char_boundary(&self.lines[c.line], c.col);
            self.push_undo_snapshot();
            self.lines[c.line].replace_range(c.col..next, "");
            true
        } else if c.line + 1 < self.lines.len() {
            self.push_undo_snapshot();
            let next_line = self.lines.remove(c.line + 1);
            self.lines[c.line].push_str(&next_line);
            true
        } else {
            false
        }
    }

    /// Cut selection; if nothing is selected, cut the entire current line (JetBrains UX).
    pub fn cut(&mut self) -> Option<String> {
        self.marked_range = None;
        self.preferred_char_col = None;
        if self.has_selection() {
            let text = self.selected_text();
            self.push_undo_snapshot();
            let (start, end) = self.ordered_selection();
            self.delete_range_internal(start, end);
            return Some(text);
        }
        let c = self.clamp_pos(self.cursor);
        let line_text = format!("{}\n", self.lines[c.line]);
        self.push_undo_snapshot();
        if self.lines.len() == 1 {
            self.lines[0].clear();
            self.anchor = TextPos::new(0, 0);
            self.cursor = TextPos::new(0, 0);
        } else {
            self.lines.remove(c.line);
            let nl = c.line.min(self.lines.len() - 1);
            let np = TextPos::new(nl, 0);
            self.anchor = np;
            self.cursor = np;
        }
        Some(line_text)
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        if self.redo_stack.len() >= 120 {
            self.redo_stack.remove(0);
        }
        self.redo_stack.push(EditSnapshot {
            lines: self.lines.clone(),
            anchor: self.anchor,
            cursor: self.cursor,
        });
        self.lines = prev.lines;
        self.anchor = self.clamp_pos(prev.anchor);
        self.cursor = self.clamp_pos(prev.cursor);
        self.preferred_char_col = None;
        self.marked_range = None;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        if self.undo_stack.len() >= 120 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(EditSnapshot {
            lines: self.lines.clone(),
            anchor: self.anchor,
            cursor: self.cursor,
        });
        self.lines = next.lines;
        self.anchor = self.clamp_pos(next.anchor);
        self.cursor = self.clamp_pos(next.cursor);
        self.preferred_char_col = None;
        self.marked_range = None;
        true
    }

    /// Replace IME composition range on the current line (used by macOS EntityInputHandler).
    pub fn ime_replace_current_line(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        mark: bool,
        new_sel_utf16: Option<Range<usize>>,
    ) {
        let c = self.clamp_pos(self.cursor);
        let line_idx = c.line;
        let line = &self.lines[line_idx];

        let target_range = if let Some(r16) = range_utf16 {
            let s = utf16_to_utf8(line, r16.start);
            let e = utf16_to_utf8(line, r16.end);
            s.min(e)..s.max(e)
        } else if let Some((ml, mr)) = &self.marked_range
            && *ml == line_idx
        {
            let s = snap_char_boundary(line, mr.start);
            let e = snap_char_boundary(line, mr.end);
            s.min(e)..s.max(e)
        } else if self.has_selection() && self.anchor.line == line_idx {
            let (s, e) = self.ordered_selection();
            s.col..e.col
        } else {
            c.col..c.col
        };

        if !mark || self.marked_range.is_none() {
            self.push_undo_snapshot();
        }

        let clean = new_text.replace("\r\n", "\n").replace('\r', "\n");
        if !mark && clean.contains('\n') {
            self.marked_range = None;
            self.anchor = TextPos::new(line_idx, target_range.start);
            self.cursor = TextPos::new(line_idx, target_range.end);
            // Pop snapshot we just pushed because insert_text pushes its own.
            let _ = self.undo_stack.pop();
            self.insert_text(&clean);
            return;
        }

        self.lines[line_idx].replace_range(target_range.clone(), &clean);
        if mark && !clean.is_empty() {
            self.marked_range = Some((line_idx, target_range.start..(target_range.start + clean.len())));
        } else {
            self.marked_range = None;
        }

        let new_col = if let Some(sel16) = new_sel_utf16 {
            let base16 = utf8_to_utf16(&self.lines[line_idx], target_range.start);
            utf16_to_utf8(&self.lines[line_idx], base16 + sel16.end)
        } else {
            target_range.start + clean.len()
        };
        let np = TextPos::new(line_idx, snap_char_boundary(&self.lines[line_idx], new_col));
        self.anchor = np;
        self.cursor = np;
        self.preferred_char_col = None;
    }
}

// ─── Shared UTF-8 / Word / Tab-Expansion Helpers ─────────────────────────────

pub fn line_selection_for_bounds(
    start: TextPos,
    end: TextPos,
    line_idx: usize,
    line_len: usize,
) -> Option<LineSelection> {
    if line_idx < start.line || line_idx > end.line {
        return None;
    }
    if start.line == end.line {
        let s = start.col.min(line_len);
        let e = end.col.min(line_len);
        if s < e {
            Some(LineSelection {
                range: s..e,
                extends_eol: false,
            })
        } else {
            None
        }
    } else if line_idx == start.line {
        let s = start.col.min(line_len);
        Some(LineSelection {
            range: s..line_len,
            extends_eol: true,
        })
    } else if line_idx == end.line {
        let e = end.col.min(line_len);
        Some(LineSelection {
            range: 0..e,
            extends_eol: false,
        })
    } else {
        Some(LineSelection {
            range: 0..line_len,
            extends_eol: true,
        })
    }
}

fn extract_text_from_slices(lines: &[&str], start: TextPos, end: TextPos) -> String {
    if lines.is_empty() || start >= end {
        return String::new();
    }
    let sl = start.line.min(lines.len() - 1);
    let el = end.line.min(lines.len() - 1);
    let sc = snap_char_boundary(lines[sl], start.col);
    let ec = snap_char_boundary(lines[el], end.col);
    if sl == el {
        return lines[sl][sc..ec].to_string();
    }
    let mut out = String::new();
    out.push_str(&lines[sl][sc..]);
    for line in &lines[(sl + 1)..el] {
        out.push('\n');
        out.push_str(line);
    }
    out.push('\n');
    out.push_str(&lines[el][..ec]);
    out
}

pub fn snap_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

pub fn prev_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = snap_char_boundary(s, idx);
    if i == 0 {
        return 0;
    }
    i -= 1;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

pub fn next_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = snap_char_boundary(s, idx);
    if i >= s.len() {
        return s.len();
    }
    i += 1;
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

fn char_class(ch: char) -> u8 {
    if ch.is_alphanumeric() || ch == '_' {
        1
    } else if ch.is_whitespace() {
        0
    } else {
        2
    }
}

pub fn word_range_at(s: &str, col: usize) -> Range<usize> {
    if s.is_empty() {
        return 0..0;
    }
    let mut idx = snap_char_boundary(s, col);
    if idx == s.len() {
        idx = prev_char_boundary(s, idx);
    }
    let Some(ch) = s[idx..].chars().next() else {
        return 0..0;
    };
    let cls = char_class(ch);
    let mut start = idx;
    while start > 0 {
        let prev = prev_char_boundary(s, start);
        if let Some(pch) = s[prev..start].chars().next()
            && char_class(pch) == cls
        {
            start = prev;
        } else {
            break;
        }
    }
    let mut end = next_char_boundary(s, idx);
    while end < s.len() {
        if let Some(nch) = s[end..].chars().next()
            && char_class(nch) == cls
        {
            end = next_char_boundary(s, end);
        } else {
            break;
        }
    }
    start..end
}

pub fn prev_word_boundary(s: &str, col: usize) -> usize {
    let mut idx = snap_char_boundary(s, col);
    if idx == 0 {
        return 0;
    }
    // Skip whitespace to the left
    while idx > 0 {
        let p = prev_char_boundary(s, idx);
        if s[p..idx].chars().all(char::is_whitespace) {
            idx = p;
        } else {
            break;
        }
    }
    if idx == 0 {
        return 0;
    }
    let p = prev_char_boundary(s, idx);
    let cls = s[p..idx].chars().next().map_or(0, char_class);
    idx = p;
    while idx > 0 {
        let p2 = prev_char_boundary(s, idx);
        if let Some(ch) = s[p2..idx].chars().next()
            && char_class(ch) == cls
        {
            idx = p2;
        } else {
            break;
        }
    }
    idx
}

pub fn next_word_boundary(s: &str, col: usize) -> usize {
    let mut idx = snap_char_boundary(s, col);
    if idx >= s.len() {
        return s.len();
    }
    let first_cls = s[idx..].chars().next().map_or(0, char_class);
    while idx < s.len() {
        if let Some(ch) = s[idx..].chars().next()
            && char_class(ch) == first_cls
        {
            idx = next_char_boundary(s, idx);
        } else {
            break;
        }
    }
    if first_cls != 0 {
        while idx < s.len() {
            if let Some(ch) = s[idx..].chars().next()
                && ch.is_whitespace()
            {
                idx = next_char_boundary(s, idx);
            } else {
                break;
            }
        }
    }
    idx
}

pub fn byte_index_for_char_col(s: &str, target_chars: usize) -> usize {
    s.char_indices()
        .nth(target_chars)
        .map_or(s.len(), |(idx, _)| idx)
}

pub fn utf16_to_utf8(s: &str, utf16_offset: usize) -> usize {
    let mut u16_count = 0usize;
    for (byte_idx, ch) in s.char_indices() {
        if u16_count >= utf16_offset {
            return byte_idx;
        }
        u16_count += ch.len_utf16();
    }
    s.len()
}

pub fn utf8_to_utf16(s: &str, utf8_offset: usize) -> usize {
    let clamped = snap_char_boundary(s, utf8_offset);
    s[..clamped].encode_utf16().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_multiline_selection_delete_and_undo_redo() {
        let mut ed = CodeEditorBuffer::from_text("alpha\nbeta gamma\ndelta\n");
        assert!(!ed.is_dirty());

        ed.set_cursor(TextPos::new(0, 2), false);
        ed.set_cursor(TextPos::new(1, 5), true);
        assert_eq!(ed.selected_text(), "pha\nbeta ");

        ed.insert_text("X\nY");
        assert_eq!(ed.assemble_text(), "alX\nYgamma\ndelta\n");
        assert!(ed.is_dirty());

        assert!(ed.undo());
        assert_eq!(ed.assemble_text(), "alpha\nbeta gamma\ndelta\n");
        assert!(!ed.is_dirty());

        assert!(ed.redo());
        assert_eq!(ed.assemble_text(), "alX\nYgamma\ndelta\n");
        assert!(ed.is_dirty());
    }

    #[test]
    fn test_auto_indent_and_tab_unindent() {
        let mut ed = CodeEditorBuffer::from_text("    fun foo() {\n    }\n");
        ed.set_cursor(TextPos::new(0, 15), false);
        ed.insert_newline_auto_indent();
        assert_eq!(ed.lines[1], "        ");
        assert_eq!(ed.cursor, TextPos::new(1, 8));

        ed.insert_text("println(\"hi\")");
        ed.set_cursor(TextPos::new(0, 0), false);
        ed.set_cursor(TextPos::new(1, 5), true);
        ed.indent_or_tab();
        assert!(ed.lines[0].starts_with("        fun"));
        assert!(ed.lines[1].starts_with("            println"));

        assert!(ed.unindent());
        assert!(ed.lines[0].starts_with("    fun"));
        assert!(ed.lines[1].starts_with("        println"));
    }

    #[test]
    fn test_word_select_smart_home_and_cjk() {
        let mut ed = CodeEditorBuffer::from_text("    val 名称 = foo_bar(123)\n");
        ed.select_word_at(TextPos::new(0, 18));
        assert_eq!(ed.selected_text(), "foo_bar");

        ed.set_cursor(TextPos::new(0, 10), false);
        ed.move_line_start_smart(false);
        assert_eq!(ed.cursor.col, 4);
        ed.move_line_start_smart(false);
        assert_eq!(ed.cursor.col, 0);
    }

    #[test]
    fn test_crlf_line_endings_preserved_on_edit_and_save() {
        let mut ed = CodeEditorBuffer::from_text("line1\r\nline2\r\n");
        assert!(ed.uses_crlf);
        assert!(!ed.is_dirty());
        assert_eq!(ed.assemble_text(), "line1\r\nline2\r\n");

        ed.set_cursor(TextPos::new(0, 5), false);
        ed.insert_text("_ok");
        assert!(ed.is_dirty());
        assert_eq!(ed.assemble_text(), "line1_ok\r\nline2\r\n");

        let sel = ReadOnlySelection {
            is_right: false,
            anchor: TextPos::new(0, 0),
            head: TextPos::new(1, 5),
            dragging: false,
        };
        assert_eq!(sel.extract_text("line1\r\nline2\r\n"), "line1\nline2");
    }
}
