pub mod merge3;
pub use merge3::*;

use std::collections::HashSet;
use std::ops::Range;

use imara_diff::{Algorithm, Diff, InternedInput, TokenSource};
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

struct SliceTokens<'a>(&'a [&'a str]);

impl<'a> TokenSource for SliceTokens<'a> {
    type Token = &'a str;
    type Tokenizer = std::iter::Copied<std::slice::Iter<'a, &'a str>>;

    fn tokenize(&self) -> Self::Tokenizer {
        self.0.iter().copied()
    }

    fn estimate_tokens(&self) -> u32 {
        self.0.len() as u32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HunkKind {
    Added,
    Deleted,
    Modified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CellKind {
    Unchanged,
    Added,
    Deleted,
    Modified,
    Empty,
}

/// Byte range inside a single line (without trailing `\n`) to highlight as word-level diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordHighlight {
    pub range: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffCell {
    /// 1-based display line number, if present.
    pub line_no: Option<usize>,
    /// 0-based index into the original file's lines array.
    pub line_index: Option<usize>,
    pub text: String,
    pub kind: CellKind,
    pub word_highlights: Vec<WordHighlight>,
}

impl DiffCell {
    pub fn empty() -> Self {
        Self {
            line_no: None,
            line_index: None,
            text: String::new(),
            kind: CellKind::Empty,
            word_highlights: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AlignedRow {
    Code {
        left: DiffCell,
        right: DiffCell,
        hunk_id: Option<usize>,
    },
    Folded {
        fold_id: usize,
        hidden_count: usize,
        old_start_line: usize,
        new_start_line: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnifiedLineKind {
    Context,
    Added,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnifiedRow {
    Line {
        old_line_no: Option<usize>,
        new_line_no: Option<usize>,
        old_line_index: Option<usize>,
        new_line_index: Option<usize>,
        text: String,
        kind: UnifiedLineKind,
        word_highlights: Vec<WordHighlight>,
        hunk_id: Option<usize>,
    },
    Folded {
        fold_id: usize,
        hidden_count: usize,
    },
}

/// A single row in an independent continuous side-by-side pane (JetBrains dual-editor style:
/// no fake empty filler rows; pure insertions/deletions on the opposite side are marked by
/// thin hairline anchors at `insert_after_marker` / `insert_before_marker`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SideRow {
    Line {
        cell: DiffCell,
        hunk_id: Option<usize>,
        /// If `Some(kind)`, a pure insertion/deletion on the opposite side sits right BEFORE this row.
        marker_before: Option<HunkKind>,
        /// If `Some(kind)`, a pure insertion/deletion on the opposite side sits right AFTER this row.
        marker_after: Option<HunkKind>,
    },
    Folded {
        fold_id: usize,
        hidden_count: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffHunk {
    pub id: usize,
    pub kind: HunkKind,
    /// 0-based line range in old text.
    pub old_lines: Range<usize>,
    /// 0-based line range in new text.
    pub new_lines: Range<usize>,
    /// Row range inside `FileDiff::aligned_rows` (visible rows).
    pub visible_row_range: Range<usize>,
    /// Row start inside `FileDiff::unified_rows`.
    pub unified_row_start: usize,
    /// Row range inside `FileDiff::left_rows` (continuous old file, zero-length for pure additions).
    pub left_side_rows: Range<usize>,
    /// Row range inside `FileDiff::right_rows` (continuous new file, zero-length for pure deletions).
    pub right_side_rows: Range<usize>,
    /// Visual row range on the left side in aligned mode.
    pub left_visual_rows: Range<usize>,
    /// Visual row range on the right side in aligned mode.
    pub right_visual_rows: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffOptions {
    pub ignore_whitespace: bool,
    pub fold_unchanged: bool,
    pub context_lines: usize,
}

impl Default for DiffOptions {
    fn default() -> Self {
        Self {
            ignore_whitespace: false,
            fold_unchanged: false,
            context_lines: 3,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FileDiff {
    pub aligned_rows: Vec<AlignedRow>,
    pub left_rows: Vec<SideRow>,
    pub right_rows: Vec<SideRow>,
    /// Monotonic anchor pairs `(left_row, right_row)` used for JetBrains-style piecewise-linear scroll sync.
    pub sync_anchors: Vec<(f32, f32)>,
    pub unified_rows: Vec<UnifiedRow>,
    pub hunks: Vec<DiffHunk>,
    pub additions: usize,
    pub deletions: usize,
    pub old_line_count: usize,
    pub new_line_count: usize,
}

impl FileDiff {
    /// Piecewise-linear mapping from a left-pane row position (float) to its synced right-pane row position.
    pub fn map_left_to_right_row(&self, left_row: f32) -> f32 {
        piecewise_map(&self.sync_anchors, left_row, true)
    }

    /// Piecewise-linear mapping from a right-pane row position (float) to its synced left-pane row position.
    pub fn map_right_to_left_row(&self, right_row: f32) -> f32 {
        piecewise_map(&self.sync_anchors, right_row, false)
    }
}

fn piecewise_map(anchors: &[(f32, f32)], value: f32, left_to_right: bool) -> f32 {
    if anchors.is_empty() {
        return value.max(0.0);
    }
    let get_src = |p: (f32, f32)| if left_to_right { p.0 } else { p.1 };
    let get_dst = |p: (f32, f32)| if left_to_right { p.1 } else { p.0 };

    if value <= get_src(anchors[0]) {
        return get_dst(anchors[0]);
    }
    let last = anchors[anchors.len() - 1];
    if value >= get_src(last) {
        return get_dst(last) + (value - get_src(last));
    }

    for win in anchors.windows(2) {
        let s0 = get_src(win[0]);
        let s1 = get_src(win[1]);
        let d0 = get_dst(win[0]);
        let d1 = get_dst(win[1]);
        if value >= s0 && value <= s1 {
            let span = s1 - s0;
            if span <= f32::EPSILON {
                return d0;
            }
            let t = (value - s0) / span;
            return d0 + t * (d1 - d0);
        }
    }
    value.max(0.0)
}

/// Split file content into lines while preserving exact line endings for lossless reconstruction.
#[derive(Debug, Clone)]
struct RawLine<'a> {
    /// Text without trailing `\r\n` or `\n` (for display).
    display: &'a str,
    /// Exact slice including trailing newline if present (for lossless reconstruction).
    raw: &'a str,
}

fn split_raw_lines(text: &str) -> Vec<RawLine<'_>> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0usize;
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            let raw = &text[start..=idx];
            let display = raw
                .strip_suffix('\n')
                .unwrap_or(raw)
                .strip_suffix('\r')
                .unwrap_or_else(|| raw.strip_suffix('\n').unwrap_or(raw));
            out.push(RawLine { display, raw });
            start = idx + 1;
        }
    }
    if start < text.len() {
        let raw = &text[start..];
        let display = raw.strip_suffix('\r').unwrap_or(raw);
        out.push(RawLine { display, raw });
    }
    out
}

fn normalize_ws(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut prev_ws = false;
    for ch in line.trim().chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    out
}

/// Compute a full line + word diff with aligned side-by-side rows, unified rows,
/// connector coordinates, and optional unchanged region folding.
pub fn compute_diff(
    old_text: &str,
    new_text: &str,
    options: DiffOptions,
    expanded_folds: &HashSet<usize>,
) -> FileDiff {
    let old_lines = split_raw_lines(old_text);
    let new_lines = split_raw_lines(new_text);

    let (old_keys, new_keys): (Vec<String>, Vec<String>) = if options.ignore_whitespace {
        (
            old_lines.iter().map(|l| normalize_ws(l.display)).collect(),
            new_lines.iter().map(|l| normalize_ws(l.display)).collect(),
        )
    } else {
        (
            old_lines.iter().map(|l| l.display.to_string()).collect(),
            new_lines.iter().map(|l| l.display.to_string()).collect(),
        )
    };

    let old_refs: Vec<&str> = old_keys.iter().map(|s| s.as_str()).collect();
    let new_refs: Vec<&str> = new_keys.iter().map(|s| s.as_str()).collect();

    let input = InternedInput::new(SliceTokens(&old_refs), SliceTokens(&new_refs));
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    if !options.ignore_whitespace {
        diff.postprocess_lines(&input);
    }

    let raw_hunks: Vec<(Range<usize>, Range<usize>)> = diff
        .hunks()
        .map(|h| (h.before.start as usize..h.before.end as usize, h.after.start as usize..h.after.end as usize))
        .collect();

    let mut additions = 0usize;
    let mut deletions = 0usize;
    let mut aligned_rows = Vec::new();
    let mut left_rows: Vec<SideRow> = Vec::with_capacity(old_lines.len());
    let mut right_rows: Vec<SideRow> = Vec::with_capacity(new_lines.len());
    let mut sync_anchors: Vec<(f32, f32)> = vec![(0.0, 0.0)];
    let mut unified_rows = Vec::new();
    let mut hunks = Vec::with_capacity(raw_hunks.len());

    let mut old_cursor = 0usize;
    let mut new_cursor = 0usize;
    let mut fold_counter = 0usize;

    let total_hunks = raw_hunks.len();

    for (hunk_id, (old_range, new_range)) in raw_hunks.into_iter().enumerate() {
        // Emit unchanged lines between previous cursor and start of this hunk.
        let unchanged_len = old_range.start.saturating_sub(old_cursor);
        if unchanged_len > 0 {
            let keep_top = if hunk_id == 0 {
                0
            } else {
                options.context_lines
            };
            let keep_bottom = options.context_lines;

            emit_unchanged_block(
                &old_lines,
                &new_lines,
                old_cursor,
                new_cursor,
                unchanged_len,
                keep_top,
                keep_bottom,
                options.fold_unchanged,
                expanded_folds,
                &mut fold_counter,
                &mut aligned_rows,
                &mut left_rows,
                &mut right_rows,
                &mut unified_rows,
            );
        }

        let old_len = old_range.len();
        let new_len = new_range.len();
        deletions += old_len;
        additions += new_len;

        let kind = match (old_len > 0, new_len > 0) {
            (false, true) => HunkKind::Added,
            (true, false) => HunkKind::Deleted,
            _ => HunkKind::Modified,
        };

        let row_start = aligned_rows.len();
        let unified_row_start = unified_rows.len();
        let left_side_start = left_rows.len();
        let right_side_start = right_rows.len();
        sync_anchors.push((left_side_start as f32, right_side_start as f32));

        let max_len = old_len.max(new_len);
        let paired_len = old_len.min(new_len);

        // Precompute word highlights for paired modified lines.
        let mut left_word_hl: Vec<Vec<WordHighlight>> = vec![Vec::new(); old_len];
        let mut right_word_hl: Vec<Vec<WordHighlight>> = vec![Vec::new(); new_len];

        if kind == HunkKind::Modified {
            for i in 0..paired_len {
                let left_text = old_lines[old_range.start + i].display;
                let right_text = new_lines[new_range.start + i].display;
                let (lhl, rhl) = compute_word_diff(left_text, right_text);
                left_word_hl[i] = lhl;
                right_word_hl[i] = rhl;
            }
        }

        // Continuous JetBrains dual-editor rows (NO fake empty filler rows!)
        for (i, hl) in left_word_hl.iter().enumerate().take(old_len) {
            let idx = old_range.start + i;
            left_rows.push(SideRow::Line {
                cell: DiffCell {
                    line_no: Some(idx + 1),
                    line_index: Some(idx),
                    text: old_lines[idx].display.to_string(),
                    kind: if kind == HunkKind::Modified {
                        CellKind::Modified
                    } else {
                        CellKind::Deleted
                    },
                    word_highlights: hl.clone(),
                },
                hunk_id: Some(hunk_id),
                marker_before: None,
                marker_after: None,
            });
        }
        for (i, hl) in right_word_hl.iter().enumerate().take(new_len) {
            let idx = new_range.start + i;
            right_rows.push(SideRow::Line {
                cell: DiffCell {
                    line_no: Some(idx + 1),
                    line_index: Some(idx),
                    text: new_lines[idx].display.to_string(),
                    kind: if kind == HunkKind::Modified {
                        CellKind::Modified
                    } else {
                        CellKind::Added
                    },
                    word_highlights: hl.clone(),
                },
                hunk_id: Some(hunk_id),
                marker_before: None,
                marker_after: None,
            });
        }

        // Mark thin hairline anchor on opposite side for pure additions/deletions
        if kind == HunkKind::Added {
            if let Some(SideRow::Line { marker_after, .. }) = left_rows.last_mut() {
                *marker_after = Some(HunkKind::Added);
            }
        } else if kind == HunkKind::Deleted
            && let Some(SideRow::Line { marker_after, .. }) = right_rows.last_mut()
        {
            *marker_after = Some(HunkKind::Deleted);
        }

        let left_side_end = left_rows.len();
        let right_side_end = right_rows.len();
        sync_anchors.push((left_side_end as f32, right_side_end as f32));

        // Side-by-side aligned rows
        for i in 0..max_len {
            let left = if i < old_len {
                let idx = old_range.start + i;
                DiffCell {
                    line_no: Some(idx + 1),
                    line_index: Some(idx),
                    text: old_lines[idx].display.to_string(),
                    kind: if kind == HunkKind::Modified {
                        CellKind::Modified
                    } else {
                        CellKind::Deleted
                    },
                    word_highlights: left_word_hl[i].clone(),
                }
            } else {
                DiffCell::empty()
            };

            let right = if i < new_len {
                let idx = new_range.start + i;
                DiffCell {
                    line_no: Some(idx + 1),
                    line_index: Some(idx),
                    text: new_lines[idx].display.to_string(),
                    kind: if kind == HunkKind::Modified {
                        CellKind::Modified
                    } else {
                        CellKind::Added
                    },
                    word_highlights: right_word_hl[i].clone(),
                }
            } else {
                DiffCell::empty()
            };

            aligned_rows.push(AlignedRow::Code {
                left,
                right,
                hunk_id: Some(hunk_id),
            });
        }

        // Unified rows for this hunk: deletions followed by additions
        for (i, hl) in left_word_hl.into_iter().enumerate() {
            let idx = old_range.start + i;
            unified_rows.push(UnifiedRow::Line {
                old_line_no: Some(idx + 1),
                new_line_no: None,
                old_line_index: Some(idx),
                new_line_index: None,
                text: old_lines[idx].display.to_string(),
                kind: UnifiedLineKind::Deleted,
                word_highlights: hl,
                hunk_id: Some(hunk_id),
            });
        }
        for (i, hl) in right_word_hl.into_iter().enumerate() {
            let idx = new_range.start + i;
            unified_rows.push(UnifiedRow::Line {
                old_line_no: None,
                new_line_no: Some(idx + 1),
                old_line_index: None,
                new_line_index: Some(idx),
                text: new_lines[idx].display.to_string(),
                kind: UnifiedLineKind::Added,
                word_highlights: hl,
                hunk_id: Some(hunk_id),
            });
        }

        let row_end = aligned_rows.len();
        let left_visual_rows = row_start..(row_start + old_len);
        let right_visual_rows = row_start..(row_start + new_len);

        hunks.push(DiffHunk {
            id: hunk_id,
            kind,
            old_lines: old_range.clone(),
            new_lines: new_range.clone(),
            visible_row_range: row_start..row_end,
            unified_row_start,
            left_side_rows: left_side_start..left_side_end,
            right_side_rows: right_side_start..right_side_end,
            left_visual_rows,
            right_visual_rows,
        });

        old_cursor = old_range.end;
        new_cursor = new_range.end;
    }

    // Trailing unchanged lines
    let trailing_len = old_lines.len().saturating_sub(old_cursor);
    if trailing_len > 0 {
        let keep_top = if total_hunks == 0 {
            trailing_len
        } else {
            options.context_lines
        };
        emit_unchanged_block(
            &old_lines,
            &new_lines,
            old_cursor,
            new_cursor,
            trailing_len,
            keep_top,
            0,
            options.fold_unchanged && total_hunks > 0,
            expanded_folds,
            &mut fold_counter,
            &mut aligned_rows,
            &mut left_rows,
            &mut right_rows,
            &mut unified_rows,
        );
    }

    // Handle pure addition/deletion at very start of file (row 0 marker_before)
    for h in &hunks {
        if h.kind == HunkKind::Added && h.left_side_rows.start == 0 && h.left_side_rows.is_empty()
            && let Some(SideRow::Line { marker_before, .. }) = left_rows.first_mut()
        {
            *marker_before = Some(HunkKind::Added);
        } else if h.kind == HunkKind::Deleted
            && h.right_side_rows.start == 0
            && h.right_side_rows.is_empty()
            && let Some(SideRow::Line { marker_before, .. }) = right_rows.first_mut()
        {
            *marker_before = Some(HunkKind::Deleted);
        }
    }

    sync_anchors.push((left_rows.len() as f32, right_rows.len() as f32));
    sync_anchors.dedup();

    FileDiff {
        aligned_rows,
        left_rows,
        right_rows,
        sync_anchors,
        unified_rows,
        hunks,
        additions,
        deletions,
        old_line_count: old_lines.len(),
        new_line_count: new_lines.len(),
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_unchanged_block(
    old_lines: &[RawLine<'_>],
    new_lines: &[RawLine<'_>],
    old_start: usize,
    new_start: usize,
    len: usize,
    keep_top: usize,
    keep_bottom: usize,
    fold_enabled: bool,
    expanded_folds: &HashSet<usize>,
    fold_counter: &mut usize,
    aligned_rows: &mut Vec<AlignedRow>,
    left_rows: &mut Vec<SideRow>,
    right_rows: &mut Vec<SideRow>,
    unified_rows: &mut Vec<UnifiedRow>,
) {
    // Only fold when hiding at least 4 lines so we don't replace 1-2 lines with a fold bar.
    let min_fold_hidden = 4;
    if fold_enabled && len >= keep_top + keep_bottom + min_fold_hidden {
        let fold_id = *fold_counter;
        *fold_counter += 1;

        if !expanded_folds.contains(&fold_id) {
            push_unchanged_slice(
                old_lines,
                new_lines,
                old_start,
                new_start,
                keep_top,
                aligned_rows,
                left_rows,
                right_rows,
                unified_rows,
            );
            let hidden_count = len - keep_top - keep_bottom;
            aligned_rows.push(AlignedRow::Folded {
                fold_id,
                hidden_count,
                old_start_line: old_start + keep_top + 1,
                new_start_line: new_start + keep_top + 1,
            });
            left_rows.push(SideRow::Folded {
                fold_id,
                hidden_count,
            });
            right_rows.push(SideRow::Folded {
                fold_id,
                hidden_count,
            });
            unified_rows.push(UnifiedRow::Folded {
                fold_id,
                hidden_count,
            });
            let bottom_offset = len - keep_bottom;
            push_unchanged_slice(
                old_lines,
                new_lines,
                old_start + bottom_offset,
                new_start + bottom_offset,
                keep_bottom,
                aligned_rows,
                left_rows,
                right_rows,
                unified_rows,
            );
            return;
        }
    }

    push_unchanged_slice(
        old_lines,
        new_lines,
        old_start,
        new_start,
        len,
        aligned_rows,
        left_rows,
        right_rows,
        unified_rows,
    );
}

#[allow(clippy::too_many_arguments)]
fn push_unchanged_slice(
    old_lines: &[RawLine<'_>],
    new_lines: &[RawLine<'_>],
    old_start: usize,
    new_start: usize,
    count: usize,
    aligned_rows: &mut Vec<AlignedRow>,
    left_rows: &mut Vec<SideRow>,
    right_rows: &mut Vec<SideRow>,
    unified_rows: &mut Vec<UnifiedRow>,
) {
    for i in 0..count {
        let oidx = old_start + i;
        let nidx = new_start + i;
        if oidx >= old_lines.len() || nidx >= new_lines.len() {
            break;
        }
        let otext = old_lines[oidx].display.to_string();
        let ntext = new_lines[nidx].display.to_string();
        let left_cell = DiffCell {
            line_no: Some(oidx + 1),
            line_index: Some(oidx),
            text: otext,
            kind: CellKind::Unchanged,
            word_highlights: Vec::new(),
        };
        let right_cell = DiffCell {
            line_no: Some(nidx + 1),
            line_index: Some(nidx),
            text: ntext.clone(),
            kind: CellKind::Unchanged,
            word_highlights: Vec::new(),
        };
        left_rows.push(SideRow::Line {
            cell: left_cell.clone(),
            hunk_id: None,
            marker_before: None,
            marker_after: None,
        });
        right_rows.push(SideRow::Line {
            cell: right_cell.clone(),
            hunk_id: None,
            marker_before: None,
            marker_after: None,
        });
        aligned_rows.push(AlignedRow::Code {
            left: left_cell,
            right: right_cell,
            hunk_id: None,
        });
        unified_rows.push(UnifiedRow::Line {
            old_line_no: Some(oidx + 1),
            new_line_no: Some(nidx + 1),
            old_line_index: Some(oidx),
            new_line_index: Some(nidx),
            text: ntext,
            kind: UnifiedLineKind::Context,
            word_highlights: Vec::new(),
            hunk_id: None,
        });
    }
}

/// Tokenize a single line into byte-sliced tokens (ASCII identifiers/numbers,
/// horizontal whitespace runs, or individual punctuation/Unicode graphemes)
/// for fast and readable inline word-level diffing.
fn tokenize_line(line: &str) -> Vec<(Range<usize>, &str)> {
    let mut tokens = Vec::new();
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_alphanumeric() || b == b'_' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            tokens.push((start..i, &line[start..i]));
        } else if b == b' ' || b == b'\t' {
            let start = i;
            i += 1;
            while i < len && (bytes[i] == b' ' || bytes[i] == b'\t') {
                i += 1;
            }
            tokens.push((start..i, &line[start..i]));
        } else if b < 128 {
            tokens.push((i..i + 1, &line[i..i + 1]));
            i += 1;
        } else {
            // Non-ASCII (CJK, emoji, etc.): segment by grapheme cluster
            let tail = &line[i..];
            if let Some(g) = tail.graphemes(true).next() {
                let end = i + g.len();
                tokens.push((i..end, &line[i..end]));
                i = end;
            } else {
                break;
            }
        }
    }
    tokens
}

/// Compute inline word-level highlight byte ranges for a pair of modified lines.
pub fn compute_word_diff(left: &str, right: &str) -> (Vec<WordHighlight>, Vec<WordHighlight>) {
    if left == right || left.len() > 4096 || right.len() > 4096 {
        return (Vec::new(), Vec::new());
    }

    let left_tokens = tokenize_line(left);
    let right_tokens = tokenize_line(right);

    let left_strs: Vec<&str> = left_tokens.iter().map(|(_, s)| *s).collect();
    let right_strs: Vec<&str> = right_tokens.iter().map(|(_, s)| *s).collect();

    let input = InternedInput::new(SliceTokens(&left_strs), SliceTokens(&right_strs));
    let diff = Diff::compute(Algorithm::Histogram, &input);

    let mut left_hl = Vec::new();
    let mut right_hl = Vec::new();

    for hunk in diff.hunks() {
        let b_start = hunk.before.start as usize;
        let b_end = hunk.before.end as usize;
        if b_start < b_end && b_end <= left_tokens.len() {
            let byte_start = left_tokens[b_start].0.start;
            let byte_end = left_tokens[b_end - 1].0.end;
            push_merged(&mut left_hl, byte_start..byte_end);
        }

        let a_start = hunk.after.start as usize;
        let a_end = hunk.after.end as usize;
        if a_start < a_end && a_end <= right_tokens.len() {
            let byte_start = right_tokens[a_start].0.start;
            let byte_end = right_tokens[a_end - 1].0.end;
            push_merged(&mut right_hl, byte_start..byte_end);
        }
    }

    (left_hl, right_hl)
}

fn push_merged(out: &mut Vec<WordHighlight>, range: Range<usize>) {
    if range.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.range.end == range.start
    {
        last.range.end = range.end;
        return;
    }
    out.push(WordHighlight { range });
}

/// Append a raw line while preventing accidental line fusion when the preceding
/// emitted line lacked a trailing newline.
fn push_raw_line_safe(out: &mut String, raw: &str) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(raw);
}

/// Append a line matching the destination file's dominant line ending (`\r\n` vs `\n`),
/// preventing mixed LF/CRLF when diffing LF Git blobs against CRLF Windows working-tree files.
fn push_line_matching_eol(out: &mut String, line: &RawLine<'_>, prefer_crlf: bool) {
    let eol = if prefer_crlf { "\r\n" } else { "\n" };
    if !out.is_empty() && !out.ends_with('\n') {
        out.push_str(eol);
    }
    if line.raw.ends_with('\n') {
        out.push_str(line.display);
        out.push_str(eol);
    } else {
        out.push_str(line.raw);
    }
}

/// Build the exact file content produced by applying ONLY the `selected_hunk_ids`
/// from `new_text` onto `old_text` (used for surgical Partial Commit).
///
/// Unselected hunks remain at their `old_text` version in the returned string,
/// while the working tree file continues to retain all changes intact.
pub fn build_partial_content(
    old_text: &str,
    new_text: &str,
    hunks: &[DiffHunk],
    selected_hunk_ids: &HashSet<usize>,
) -> String {
    let old_lines = split_raw_lines(old_text);
    let new_lines = split_raw_lines(new_text);
    // When `old_text` is LF-only (standard Git blob) and `new_text` is CRLF (Windows `autocrlf=true`),
    // normalize selected hunk lines to LF so partial commits never mix CRLF into LF blobs.
    let normalize_new_to_lf =
        !old_text.is_empty() && !old_text.contains("\r\n") && new_text.contains("\r\n");

    let mut out = String::with_capacity(old_text.len().max(new_text.len()) + 8);
    let mut old_cursor = 0usize;

    for hunk in hunks {
        // Copy unchanged old lines before this hunk
        for line in &old_lines[old_cursor..hunk.old_lines.start.min(old_lines.len())] {
            push_raw_line_safe(&mut out, line.raw);
        }

        if selected_hunk_ids.contains(&hunk.id) {
            for line in &new_lines[hunk.new_lines.start.min(new_lines.len())
                ..hunk.new_lines.end.min(new_lines.len())]
            {
                if normalize_new_to_lf {
                    push_line_matching_eol(&mut out, line, false);
                } else {
                    push_raw_line_safe(&mut out, line.raw);
                }
            }
        } else {
            for line in &old_lines[hunk.old_lines.start.min(old_lines.len())
                ..hunk.old_lines.end.min(old_lines.len())]
            {
                push_raw_line_safe(&mut out, line.raw);
            }
        }

        old_cursor = hunk.old_lines.end.min(old_lines.len());
    }

    for line in &old_lines[old_cursor..] {
        push_raw_line_safe(&mut out, line.raw);
    }

    out
}

/// Revert a single hunk in `new_text` back to its `old_text` lines, leaving every
/// other hunk in `new_text` completely untouched.
pub fn revert_hunk_in_text(old_text: &str, new_text: &str, hunk: &DiffHunk) -> String {
    let old_lines = split_raw_lines(old_text);
    let new_lines = split_raw_lines(new_text);
    // Preserve CRLF line endings when reverting a hunk inside a CRLF working-tree file on Windows.
    let target_crlf = new_text.contains("\r\n");

    let mut out = String::with_capacity(new_text.len() + 8);
    let new_start = hunk.new_lines.start.min(new_lines.len());
    let new_end = hunk.new_lines.end.min(new_lines.len());
    let old_start = hunk.old_lines.start.min(old_lines.len());
    let old_end = hunk.old_lines.end.min(old_lines.len());

    for line in &new_lines[..new_start] {
        push_raw_line_safe(&mut out, line.raw);
    }
    for line in &old_lines[old_start..old_end] {
        if target_crlf {
            push_line_matching_eol(&mut out, line, true);
        } else {
            push_raw_line_safe(&mut out, line.raw);
        }
    }
    for line in &new_lines[new_end..] {
        push_raw_line_safe(&mut out, line.raw);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn test_word_diff_basic_and_cjk() {
        let (l, r) = compute_word_diff("let count = 10; // 旧注释", "let total = 42; // 新注释");
        assert!(!l.is_empty());
        assert!(!r.is_empty());
        assert!(l.iter().any(|h| &"let count = 10; // 旧注释"[h.range.clone()] == "count"));
        assert!(r.iter().any(|h| &"let total = 42; // 新注释"[h.range.clone()] == "total"));
    }

    #[test]
    fn test_partial_content_and_single_hunk_revert() {
        let old = "\
line 1
line 2
line 3
line 4
line 5
line 6
line 7
line 8
line 9
line 10
line 11
line 12
";
        let new = "\
line 1 MOD
line 2
line 3
line 4
line 5
line 6 MOD
line 7
line 8
line 9
line 10
line 11
line 12 MOD
";
        let diff = compute_diff(old, new, DiffOptions::default(), &HashSet::new());
        assert_eq!(diff.hunks.len(), 3);

        // Select only hunk 0 and hunk 2
        let selected: HashSet<usize> = [0, 2].into_iter().collect();
        let partial = build_partial_content(old, new, &diff.hunks, &selected);
        assert!(partial.contains("line 1 MOD"));
        assert!(partial.contains("line 6\n"));
        assert!(!partial.contains("line 6 MOD"));
        assert!(partial.contains("line 12 MOD"));

        // Revert only middle hunk (hunk 1)
        let reverted = revert_hunk_in_text(old, new, &diff.hunks[1]);
        assert!(reverted.contains("line 1 MOD"));
        assert!(reverted.contains("line 6\n"));
        assert!(!reverted.contains("line 6 MOD"));
        assert!(reverted.contains("line 12 MOD"));
    }

    #[test]
    fn test_crlf_preservation_in_revert_and_lf_normalization_in_partial_commit() {
        // Simulate Windows `core.autocrlf=true`: Git blob is LF, working tree file is CRLF.
        let old_lf = "a\nb\nc\nd\ne\nf\ng\n";
        let new_crlf = "a MOD\r\nb\r\nc\r\nd\r\ne\r\nf\r\ng MOD\r\n";

        let diff = compute_diff(old_lf, new_crlf, DiffOptions::default(), &HashSet::new());
        assert_eq!(diff.hunks.len(), 2);

        // Partial commit of hunk 0 onto LF blob must remain pure LF (no stray `\r`)
        let selected: HashSet<usize> = [0].into_iter().collect();
        let partial = build_partial_content(old_lf, new_crlf, &diff.hunks, &selected);
        assert_eq!(partial, "a MOD\nb\nc\nd\ne\nf\ng\n");
        assert!(!partial.contains('\r'));

        // Reverting hunk 0 inside CRLF working tree must keep pure CRLF throughout
        let reverted = revert_hunk_in_text(old_lf, new_crlf, &diff.hunks[0]);
        assert_eq!(reverted, "a\r\nb\r\nc\r\nd\r\ne\r\nf\r\ng MOD\r\n");
    }

    #[test]
    fn test_folding_and_expand() {
        let mut old = String::new();
        let mut new = String::new();
        for i in 1..=60 {
            old.push_str(&format!("fn line_{i}() {{}}\n"));
            if i == 5 || i == 55 {
                new.push_str(&format!("fn line_{i}_changed() {{}}\n"));
            } else {
                new.push_str(&format!("fn line_{i}() {{}}\n"));
            }
        }

        let diff_folded = compute_diff(
            &old,
            &new,
            DiffOptions {
                fold_unchanged: true,
                ..DiffOptions::default()
            },
            &HashSet::new(),
        );
        assert_eq!(diff_folded.hunks.len(), 2);
        let folded_count = diff_folded
            .aligned_rows
            .iter()
            .filter(|r| matches!(r, AlignedRow::Folded { .. }))
            .count();
        assert!(folded_count >= 1);

        let all_folds: HashSet<usize> = (0..10).collect();
        let diff_expanded = compute_diff(
            &old,
            &new,
            DiffOptions {
                fold_unchanged: true,
                ..DiffOptions::default()
            },
            &all_folds,
        );
        assert_eq!(diff_expanded.aligned_rows.len(), 60);
        assert_eq!(diff_expanded.left_rows.len(), 60);
        assert_eq!(diff_expanded.right_rows.len(), 60);
    }

    #[test]
    fn test_missing_trailing_newline_does_not_fuse_lines() {
        let old = "a\nb"; // no trailing newline
        let new = "a\nb\nc\n";
        let diff = compute_diff(old, new, DiffOptions::default(), &HashSet::new());
        assert_eq!(diff.hunks.len(), 1);
        let selected: HashSet<usize> = [0].into_iter().collect();
        let partial = build_partial_content(old, new, &diff.hunks, &selected);
        assert_eq!(partial, "a\nb\nc\n");

        // Symmetric revert test: reverting deletion of c\n when working copy lacks trailing newline
        let diff_del = compute_diff(new, old, DiffOptions::default(), &HashSet::new());
        assert_eq!(diff_del.hunks.len(), 1);
        let reverted = revert_hunk_in_text(new, old, &diff_del.hunks[0]);
        assert_eq!(reverted, "a\nb\nc\n");
    }

    #[test]
    fn test_performance_10k_lines_500_edits_under_50ms() {
        let mut old = String::with_capacity(400_000);
        let mut new = String::with_capacity(400_000);
        for i in 0..10_000 {
            old.push_str(&format!(
                "pub fn compute_metric_{i}(value: i64) -> i64 {{ value * 2 + {i} }}\n"
            ));
            if i % 20 == 0 {
                // 500 modified lines across 10,000 lines
                new.push_str(&format!(
                    "pub fn compute_metric_{i}(input: i64) -> i64 {{ input * 3 + {i} }}\n"
                ));
            } else {
                new.push_str(&format!(
                    "pub fn compute_metric_{i}(value: i64) -> i64 {{ value * 2 + {i} }}\n"
                ));
            }
        }

        let start = Instant::now();
        let diff = compute_diff(&old, &new, DiffOptions::default(), &HashSet::new());
        let elapsed = start.elapsed();
        assert_eq!(diff.hunks.len(), 500);
        assert_eq!(diff.additions, 500);
        assert_eq!(diff.deletions, 500);
        println!(
            "10,000-line / 500-edit full line+word diff computed in {:?}",
            elapsed
        );
        // Debug builds can be slightly slower than release, keep generous bound in debug and strict <50ms check in release!
        #[cfg(not(debug_assertions))]
        assert!(
            elapsed.as_millis() < 50,
            "Expected < 50ms in release mode, got {:?}",
            elapsed
        );
        #[cfg(debug_assertions)]
        assert!(
            elapsed.as_millis() < 500,
            "Expected < 500ms in debug mode, got {:?}",
            elapsed
        );
    }
}
