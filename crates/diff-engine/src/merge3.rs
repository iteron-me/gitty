use std::ops::Range;

use imara_diff::{Algorithm, Diff, InternedInput, TokenSource};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NonConflictState {
    /// Not yet applied — Center still shows Base, gutter displays `»`/`×` or `«`/`×`.
    Pending,
    /// Applied into Center.
    Accepted,
    /// Explicitly ignored — Center keeps Base.
    Ignored,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictResolution {
    Unresolved,
    AcceptedOurs,
    AcceptedTheirs,
    AcceptedBothOursFirst,
    AcceptedBothTheirsFirst,
    IgnoredBoth,
    AiResolved(Vec<String>),
    Custom(Vec<String>),
}

impl ConflictResolution {
    pub fn is_resolved(&self) -> bool {
        !matches!(self, Self::Unresolved)
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Unresolved => "Conflict",
            Self::AcceptedOurs => "Left",
            Self::AcceptedTheirs => "Right",
            Self::AcceptedBothOursFirst => "Left + Right",
            Self::AcceptedBothTheirsFirst => "Right + Left",
            Self::IgnoredBoth => "Ignored",
            Self::AiResolved(_) => "AI Merged",
            Self::Custom(_) => "Edited",
        }
    }

    pub fn left_applied(&self) -> bool {
        matches!(
            self,
            Self::AcceptedOurs
                | Self::AcceptedBothOursFirst
                | Self::AcceptedBothTheirsFirst
                | Self::AiResolved(_)
                | Self::Custom(_)
        )
    }

    pub fn right_applied(&self) -> bool {
        matches!(
            self,
            Self::AcceptedTheirs
                | Self::AcceptedBothOursFirst
                | Self::AcceptedBothTheirsFirst
                | Self::AiResolved(_)
                | Self::Custom(_)
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeChunkKind {
    Common,
    /// Non-conflicting change on the Local (Left) side.
    OursOnly {
        state: NonConflictState,
    },
    /// Non-conflicting change on the Incoming (Right) side.
    TheirsOnly {
        state: NonConflictState,
    },
    /// Both sides made the identical change (auto-applied).
    BothIdentical,
    /// Conflicting modifications on both sides.
    Conflict {
        conflict_id: usize,
        resolution: ConflictResolution,
        left_ignored: bool,
        right_ignored: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeChunk {
    pub kind: MergeChunkKind,
    pub base_lines: Vec<String>,
    pub ours_lines: Vec<String>,
    pub theirs_lines: Vec<String>,
    /// Optional direct manual edits made by the user in the Center Result pane for non-conflict chunks.
    pub custom_lines: Option<Vec<String>>,
    /// 0-based line range in the full `ours` document.
    pub ours_range: Range<usize>,
    /// 0-based line range in the full `theirs` document.
    pub theirs_range: Range<usize>,
}

impl MergeChunk {
    pub fn result_lines(&self) -> Vec<String> {
        if let Some(edited) = &self.custom_lines {
            return edited.clone();
        }
        match &self.kind {
            MergeChunkKind::Common | MergeChunkKind::BothIdentical => self.ours_lines.clone(),
            MergeChunkKind::OursOnly { state } => match state {
                NonConflictState::Accepted => self.ours_lines.clone(),
                NonConflictState::Pending | NonConflictState::Ignored => self.base_lines.clone(),
            },
            MergeChunkKind::TheirsOnly { state } => match state {
                NonConflictState::Accepted => self.theirs_lines.clone(),
                NonConflictState::Pending | NonConflictState::Ignored => self.base_lines.clone(),
            },
            MergeChunkKind::Conflict { resolution, .. } => match resolution {
                ConflictResolution::Unresolved => self.base_lines.clone(),
                ConflictResolution::AcceptedOurs => self.ours_lines.clone(),
                ConflictResolution::AcceptedTheirs => self.theirs_lines.clone(),
                ConflictResolution::AcceptedBothOursFirst => {
                    let mut out = self.ours_lines.clone();
                    out.extend(self.theirs_lines.iter().cloned());
                    out
                }
                ConflictResolution::AcceptedBothTheirsFirst => {
                    let mut out = self.theirs_lines.clone();
                    out.extend(self.ours_lines.iter().cloned());
                    out
                }
                ConflictResolution::IgnoredBoth => Vec::new(),
                ConflictResolution::AiResolved(lines) | ConflictResolution::Custom(lines) => {
                    lines.clone()
                }
            },
        }
    }

    pub fn is_unresolved_conflict(&self) -> bool {
        matches!(
            self.kind,
            MergeChunkKind::Conflict {
                resolution: ConflictResolution::Unresolved,
                ..
            }
        )
    }

    pub fn is_pending_non_conflict(&self) -> bool {
        matches!(
            self.kind,
            MergeChunkKind::OursOnly {
                state: NonConflictState::Pending
            } | MergeChunkKind::TheirsOnly {
                state: NonConflictState::Pending
            }
        )
    }

    pub fn conflict_id(&self) -> Option<usize> {
        match self.kind {
            MergeChunkKind::Conflict { conflict_id, .. } => Some(conflict_id),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictContext {
    pub conflict_id: usize,
    pub before_lines: Vec<String>,
    pub base_lines: Vec<String>,
    pub ours_lines: Vec<String>,
    pub theirs_lines: Vec<String>,
    pub after_lines: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeCellStyle {
    Common,
    OursChange,
    TheirsChange,
    ConflictUnresolved,
    ConflictResolved,
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeCell {
    pub line_no: Option<usize>,
    pub line_index: Option<usize>,
    pub text: String,
    pub style: MergeCellStyle,
}

impl MergeCell {
    pub fn empty() -> Self {
        Self {
            line_no: None,
            line_index: None,
            text: String::new(),
            style: MergeCellStyle::Empty,
        }
    }
}

/// Interactive gutter action displayed on the Left↔Center or Center↔Right divider
/// directly adjacent to a change or conflict block (JetBrains 3-Way Merge style).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GutterSideAction {
    pub chunk_index: usize,
    pub is_conflict: bool,
    pub can_apply: bool,
    pub can_ignore: bool,
    pub applied: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum MergeDisplayRow {
    ConflictHeader {
        chunk_index: usize,
        conflict_id: usize,
        resolution: ConflictResolution,
        ours_count: usize,
        theirs_count: usize,
    },
    Code {
        chunk_index: usize,
        conflict_id: Option<usize>,
        /// 0-based line index inside this chunk's editable Center Result lines (or `Some(0)` on an empty conflict row).
        center_chunk_line: Option<usize>,
        left: MergeCell,
        center: MergeCell,
        right: MergeCell,
        left_gutter: Option<GutterSideAction>,
        right_gutter: Option<GutterSideAction>,
        unresolved_placeholder: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct Merge3Document {
    pub chunks: Vec<MergeChunk>,
    pub ours_full_text: String,
    pub theirs_full_text: String,
    pub uses_crlf: bool,
    pub trailing_newline: bool,
}

impl Merge3Document {
    pub fn conflict_count(&self) -> usize {
        self.chunks
            .iter()
            .filter(|c| matches!(c.kind, MergeChunkKind::Conflict { .. }))
            .count()
    }

    pub fn unresolved_count(&self) -> usize {
        self.chunks
            .iter()
            .filter(|c| c.is_unresolved_conflict())
            .count()
    }

    pub fn pending_non_conflicting_count(&self) -> usize {
        self.chunks
            .iter()
            .filter(|c| c.is_pending_non_conflict())
            .count()
    }

    pub fn pending_ours_non_conflicting_count(&self) -> usize {
        self.chunks
            .iter()
            .filter(|c| {
                matches!(
                    c.kind,
                    MergeChunkKind::OursOnly {
                        state: NonConflictState::Pending
                    }
                )
            })
            .count()
    }

    pub fn pending_theirs_non_conflicting_count(&self) -> usize {
        self.chunks
            .iter()
            .filter(|c| {
                matches!(
                    c.kind,
                    MergeChunkKind::TheirsOnly {
                        state: NonConflictState::Pending
                    }
                )
            })
            .count()
    }

    pub fn unresolved_conflict_ids(&self) -> Vec<usize> {
        self.chunks
            .iter()
            .filter_map(|c| match &c.kind {
                MergeChunkKind::Conflict {
                    conflict_id,
                    resolution: ConflictResolution::Unresolved,
                    ..
                } => Some(*conflict_id),
                _ => None,
            })
            .collect()
    }

    pub fn resolve_conflict(&mut self, target_id: usize, next_res: ConflictResolution) -> bool {
        for chunk in &mut self.chunks {
            if let MergeChunkKind::Conflict {
                conflict_id,
                resolution,
                left_ignored,
                right_ignored,
            } = &mut chunk.kind
                && *conflict_id == target_id
            {
                chunk.custom_lines = None;
                *resolution = next_res;
                if matches!(resolution, ConflictResolution::Unresolved) {
                    *left_ignored = false;
                    *right_ignored = false;
                }
                return true;
            }
        }
        false
    }

    /// JetBrains Left↔Center `»` button:
    /// - On a non-conflicting Left chunk: accepts Left into Center.
    /// - On a Conflict: accepts Left, OR if Right was already accepted, appends Left after Right (`Right + Left`)!
    pub fn apply_left_chunk(&mut self, chunk_index: usize) -> bool {
        let Some(chunk) = self.chunks.get_mut(chunk_index) else {
            return false;
        };
        match &mut chunk.kind {
            MergeChunkKind::OursOnly { state } => {
                chunk.custom_lines = None;
                *state = NonConflictState::Accepted;
                true
            }
            MergeChunkKind::Conflict {
                resolution,
                left_ignored,
                ..
            } => {
                chunk.custom_lines = None;
                *left_ignored = false;
                *resolution = match &*resolution {
                    ConflictResolution::Unresolved | ConflictResolution::IgnoredBoth => {
                        ConflictResolution::AcceptedOurs
                    }
                    ConflictResolution::AcceptedTheirs => {
                        ConflictResolution::AcceptedBothTheirsFirst
                    }
                    other => other.clone(),
                };
                true
            }
            _ => false,
        }
    }

    /// JetBrains Center↔Right `«` button:
    /// - On a non-conflicting Right chunk: accepts Right into Center.
    /// - On a Conflict: accepts Right, OR if Left was already accepted, appends Right after Left (`Left + Right`)!
    pub fn apply_right_chunk(&mut self, chunk_index: usize) -> bool {
        let Some(chunk) = self.chunks.get_mut(chunk_index) else {
            return false;
        };
        match &mut chunk.kind {
            MergeChunkKind::TheirsOnly { state } => {
                chunk.custom_lines = None;
                *state = NonConflictState::Accepted;
                true
            }
            MergeChunkKind::Conflict {
                resolution,
                right_ignored,
                ..
            } => {
                chunk.custom_lines = None;
                *right_ignored = false;
                *resolution = match &*resolution {
                    ConflictResolution::Unresolved | ConflictResolution::IgnoredBoth => {
                        ConflictResolution::AcceptedTheirs
                    }
                    ConflictResolution::AcceptedOurs => ConflictResolution::AcceptedBothOursFirst,
                    other => other.clone(),
                };
                true
            }
            _ => false,
        }
    }

    /// JetBrains Left↔Center `×` button: ignore/dismiss Left change.
    pub fn ignore_left_chunk(&mut self, chunk_index: usize) -> bool {
        let Some(chunk) = self.chunks.get_mut(chunk_index) else {
            return false;
        };
        match &mut chunk.kind {
            MergeChunkKind::OursOnly { state } => {
                chunk.custom_lines = None;
                *state = NonConflictState::Ignored;
                true
            }
            MergeChunkKind::Conflict {
                resolution,
                left_ignored,
                right_ignored,
                ..
            } => {
                chunk.custom_lines = None;
                *left_ignored = true;
                *resolution = match &*resolution {
                    ConflictResolution::AcceptedOurs => {
                        if *right_ignored {
                            ConflictResolution::IgnoredBoth
                        } else {
                            ConflictResolution::Unresolved
                        }
                    }
                    ConflictResolution::AcceptedBothOursFirst
                    | ConflictResolution::AcceptedBothTheirsFirst => {
                        ConflictResolution::AcceptedTheirs
                    }
                    ConflictResolution::Unresolved if *right_ignored => {
                        ConflictResolution::IgnoredBoth
                    }
                    other => other.clone(),
                };
                true
            }
            _ => false,
        }
    }

    /// JetBrains Center↔Right `×` button: ignore/dismiss Right change.
    pub fn ignore_right_chunk(&mut self, chunk_index: usize) -> bool {
        let Some(chunk) = self.chunks.get_mut(chunk_index) else {
            return false;
        };
        match &mut chunk.kind {
            MergeChunkKind::TheirsOnly { state } => {
                chunk.custom_lines = None;
                *state = NonConflictState::Ignored;
                true
            }
            MergeChunkKind::Conflict {
                resolution,
                left_ignored,
                right_ignored,
                ..
            } => {
                chunk.custom_lines = None;
                *right_ignored = true;
                *resolution = match &*resolution {
                    ConflictResolution::AcceptedTheirs => {
                        if *left_ignored {
                            ConflictResolution::IgnoredBoth
                        } else {
                            ConflictResolution::Unresolved
                        }
                    }
                    ConflictResolution::AcceptedBothOursFirst
                    | ConflictResolution::AcceptedBothTheirsFirst => {
                        ConflictResolution::AcceptedOurs
                    }
                    ConflictResolution::Unresolved if *left_ignored => {
                        ConflictResolution::IgnoredBoth
                    }
                    other => other.clone(),
                };
                true
            }
            _ => false,
        }
    }

    /// Apply direct manual inline edits to a chunk in the Center Result pane.
    /// Editing an unresolved Conflict automatically marks it resolved as `Custom`.
    pub fn set_chunk_manual_lines(&mut self, chunk_index: usize, lines: Vec<String>) -> bool {
        let Some(chunk) = self.chunks.get_mut(chunk_index) else {
            return false;
        };
        match &mut chunk.kind {
            MergeChunkKind::Conflict { resolution, .. } => {
                chunk.custom_lines = None;
                *resolution = ConflictResolution::Custom(lines);
                true
            }
            MergeChunkKind::OursOnly { state } | MergeChunkKind::TheirsOnly { state } => {
                *state = NonConflictState::Accepted;
                chunk.custom_lines = Some(lines);
                true
            }
            MergeChunkKind::Common | MergeChunkKind::BothIdentical => {
                chunk.custom_lines = Some(lines);
                true
            }
        }
    }

    /// Iconic JetBrains "Apply All Non-Conflicting Changes" action:
    /// merges every pending Left-only and Right-only change straight into Center, leaving
    /// only true conflicts for manual / AI resolution.
    pub fn apply_all_non_conflicting(&mut self) -> usize {
        let mut applied = 0usize;
        for chunk in &mut self.chunks {
            match &mut chunk.kind {
                MergeChunkKind::OursOnly { state } | MergeChunkKind::TheirsOnly { state }
                    if *state == NonConflictState::Pending =>
                {
                    *state = NonConflictState::Accepted;
                    applied += 1;
                }
                _ => {}
            }
        }
        applied
    }

    pub fn apply_all_non_conflicting_ours(&mut self) -> usize {
        let mut applied = 0usize;
        for chunk in &mut self.chunks {
            if let MergeChunkKind::OursOnly { state } = &mut chunk.kind
                && *state == NonConflictState::Pending
            {
                *state = NonConflictState::Accepted;
                applied += 1;
            }
        }
        applied
    }

    pub fn apply_all_non_conflicting_theirs(&mut self) -> usize {
        let mut applied = 0usize;
        for chunk in &mut self.chunks {
            if let MergeChunkKind::TheirsOnly { state } = &mut chunk.kind
                && *state == NonConflictState::Pending
            {
                *state = NonConflictState::Accepted;
                applied += 1;
            }
        }
        applied
    }

    pub fn conflict_context(
        &self,
        target_id: usize,
        context_lines: usize,
    ) -> Option<ConflictContext> {
        let idx = self
            .chunks
            .iter()
            .position(|c| c.conflict_id() == Some(target_id))?;
        let chunk = &self.chunks[idx];

        let mut before = Vec::new();
        for prev in self.chunks[..idx].iter().rev() {
            let lines = prev.result_lines();
            for l in lines.into_iter().rev() {
                before.push(l);
                if before.len() >= context_lines {
                    break;
                }
            }
            if before.len() >= context_lines {
                break;
            }
        }
        before.reverse();

        let mut after = Vec::new();
        for next in &self.chunks[idx + 1..] {
            for l in next.result_lines() {
                after.push(l);
                if after.len() >= context_lines {
                    break;
                }
            }
            if after.len() >= context_lines {
                break;
            }
        }

        Some(ConflictContext {
            conflict_id: target_id,
            before_lines: before,
            base_lines: chunk.base_lines.clone(),
            ours_lines: chunk.ours_lines.clone(),
            theirs_lines: chunk.theirs_lines.clone(),
            after_lines: after,
        })
    }

    pub fn assemble_result_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for chunk in &self.chunks {
            if chunk.is_unresolved_conflict() {
                out.push("<<<<<<< OURS".to_string());
                out.extend(chunk.ours_lines.iter().cloned());
                out.push("=======".to_string());
                out.extend(chunk.theirs_lines.iter().cloned());
                out.push(">>>>>>> THEIRS".to_string());
            } else {
                out.extend(chunk.result_lines());
            }
        }
        out
    }

    pub fn assemble_result(&self) -> String {
        let lines = self.assemble_result_lines();
        join_lines_with_meta(&lines, self.uses_crlf, self.trailing_newline)
    }

    pub fn build_display_rows(&self) -> (Vec<MergeDisplayRow>, String) {
        let mut rows = Vec::new();
        let mut center_lines_for_hl: Vec<String> = Vec::new();

        for (chunk_index, chunk) in self.chunks.iter().enumerate() {
            let result_lines = chunk.result_lines();
            let is_unresolved = chunk.is_unresolved_conflict();
            let conflict_id = chunk.conflict_id();

            if let MergeChunkKind::Conflict {
                conflict_id: cid,
                resolution,
                ..
            } = &chunk.kind
            {
                rows.push(MergeDisplayRow::ConflictHeader {
                    chunk_index,
                    conflict_id: *cid,
                    resolution: resolution.clone(),
                    ours_count: chunk.ours_lines.len(),
                    theirs_count: chunk.theirs_lines.len(),
                });
            }

            let left_count = chunk.ours_lines.len();
            let right_count = chunk.theirs_lines.len();
            let center_count = if is_unresolved {
                result_lines.len().max(1)
            } else {
                result_lines.len()
            };
            let row_count = left_count.max(right_count).max(center_count).max(
                if matches!(
                    chunk.kind,
                    MergeChunkKind::OursOnly { .. }
                        | MergeChunkKind::TheirsOnly { .. }
                        | MergeChunkKind::Conflict { .. }
                ) {
                    1
                } else {
                    0
                },
            );
            if row_count == 0 {
                continue;
            }

            let (left_style, center_style, right_style) = match &chunk.kind {
                MergeChunkKind::Common | MergeChunkKind::BothIdentical => (
                    MergeCellStyle::Common,
                    MergeCellStyle::Common,
                    MergeCellStyle::Common,
                ),
                MergeChunkKind::OursOnly { state } => match state {
                    NonConflictState::Pending => (
                        MergeCellStyle::OursChange,
                        MergeCellStyle::Common,
                        MergeCellStyle::Common,
                    ),
                    NonConflictState::Accepted => (
                        MergeCellStyle::OursChange,
                        MergeCellStyle::OursChange,
                        MergeCellStyle::Common,
                    ),
                    NonConflictState::Ignored => (
                        MergeCellStyle::Common,
                        MergeCellStyle::Common,
                        MergeCellStyle::Common,
                    ),
                },
                MergeChunkKind::TheirsOnly { state } => match state {
                    NonConflictState::Pending => (
                        MergeCellStyle::Common,
                        MergeCellStyle::Common,
                        MergeCellStyle::TheirsChange,
                    ),
                    NonConflictState::Accepted => (
                        MergeCellStyle::Common,
                        MergeCellStyle::TheirsChange,
                        MergeCellStyle::TheirsChange,
                    ),
                    NonConflictState::Ignored => (
                        MergeCellStyle::Common,
                        MergeCellStyle::Common,
                        MergeCellStyle::Common,
                    ),
                },
                MergeChunkKind::Conflict { resolution, .. } => {
                    if resolution.is_resolved() {
                        (
                            MergeCellStyle::OursChange,
                            MergeCellStyle::ConflictResolved,
                            MergeCellStyle::TheirsChange,
                        )
                    } else {
                        (
                            MergeCellStyle::ConflictUnresolved,
                            MergeCellStyle::ConflictUnresolved,
                            MergeCellStyle::ConflictUnresolved,
                        )
                    }
                }
            };

            let (chunk_left_gutter, chunk_right_gutter) = match &chunk.kind {
                MergeChunkKind::OursOnly { state } => (
                    match state {
                        NonConflictState::Pending => Some(GutterSideAction {
                            chunk_index,
                            is_conflict: false,
                            can_apply: true,
                            can_ignore: true,
                            applied: false,
                        }),
                        NonConflictState::Accepted => Some(GutterSideAction {
                            chunk_index,
                            is_conflict: false,
                            can_apply: false,
                            can_ignore: true,
                            applied: true,
                        }),
                        NonConflictState::Ignored => Some(GutterSideAction {
                            chunk_index,
                            is_conflict: false,
                            can_apply: true,
                            can_ignore: false,
                            applied: false,
                        }),
                    },
                    None,
                ),
                MergeChunkKind::TheirsOnly { state } => (
                    None,
                    match state {
                        NonConflictState::Pending => Some(GutterSideAction {
                            chunk_index,
                            is_conflict: false,
                            can_apply: true,
                            can_ignore: true,
                            applied: false,
                        }),
                        NonConflictState::Accepted => Some(GutterSideAction {
                            chunk_index,
                            is_conflict: false,
                            can_apply: false,
                            can_ignore: true,
                            applied: true,
                        }),
                        NonConflictState::Ignored => Some(GutterSideAction {
                            chunk_index,
                            is_conflict: false,
                            can_apply: true,
                            can_ignore: false,
                            applied: false,
                        }),
                    },
                ),
                MergeChunkKind::Conflict {
                    resolution,
                    left_ignored,
                    right_ignored,
                    ..
                } => {
                    let l_applied = resolution.left_applied();
                    let r_applied = resolution.right_applied();
                    let can_apply_l = !l_applied
                        && !matches!(
                            resolution,
                            ConflictResolution::AiResolved(_) | ConflictResolution::Custom(_)
                        );
                    let can_apply_r = !r_applied
                        && !matches!(
                            resolution,
                            ConflictResolution::AiResolved(_) | ConflictResolution::Custom(_)
                        );
                    let can_ignore_l = !*left_ignored
                        && !matches!(
                            resolution,
                            ConflictResolution::AiResolved(_) | ConflictResolution::Custom(_)
                        );
                    let can_ignore_r = !*right_ignored
                        && !matches!(
                            resolution,
                            ConflictResolution::AiResolved(_) | ConflictResolution::Custom(_)
                        );
                    (
                        Some(GutterSideAction {
                            chunk_index,
                            is_conflict: true,
                            can_apply: can_apply_l,
                            can_ignore: can_ignore_l,
                            applied: l_applied,
                        }),
                        Some(GutterSideAction {
                            chunk_index,
                            is_conflict: true,
                            can_apply: can_apply_r,
                            can_ignore: can_ignore_r,
                            applied: r_applied,
                        }),
                    )
                }
                _ => (None, None),
            };

            for i in 0..row_count {
                let left = if i < left_count {
                    let idx = chunk.ours_range.start + i;
                    MergeCell {
                        line_no: Some(idx + 1),
                        line_index: Some(idx),
                        text: chunk.ours_lines[i].clone(),
                        style: left_style,
                    }
                } else {
                    MergeCell::empty()
                };

                let right = if i < right_count {
                    let idx = chunk.theirs_range.start + i;
                    MergeCell {
                        line_no: Some(idx + 1),
                        line_index: Some(idx),
                        text: chunk.theirs_lines[i].clone(),
                        style: right_style,
                    }
                } else {
                    MergeCell::empty()
                };

                let (center, placeholder) = if is_unresolved {
                    if i < result_lines.len() {
                        let c_idx = center_lines_for_hl.len();
                        let line_txt = result_lines[i].clone();
                        center_lines_for_hl.push(line_txt.clone());
                        (
                            MergeCell {
                                line_no: Some(c_idx + 1),
                                line_index: Some(c_idx),
                                text: line_txt,
                                style: MergeCellStyle::ConflictUnresolved,
                            },
                            None,
                        )
                    } else {
                        let ph = if i == 0 && result_lines.is_empty() {
                            Some("Click » / «, or type here to resolve".to_string())
                        } else {
                            None
                        };
                        (
                            MergeCell {
                                line_no: None,
                                line_index: None,
                                text: String::new(),
                                style: MergeCellStyle::ConflictUnresolved,
                            },
                            ph,
                        )
                    }
                } else if i < result_lines.len() {
                    let c_idx = center_lines_for_hl.len();
                    let line_txt = result_lines[i].clone();
                    center_lines_for_hl.push(line_txt.clone());
                    (
                        MergeCell {
                            line_no: Some(c_idx + 1),
                            line_index: Some(c_idx),
                            text: line_txt,
                            style: center_style,
                        },
                        None,
                    )
                } else {
                    (MergeCell::empty(), None)
                };

                let center_chunk_line = if i < result_lines.len() {
                    Some(i)
                } else if i == 0 && result_lines.is_empty() {
                    Some(0)
                } else {
                    None
                };

                rows.push(MergeDisplayRow::Code {
                    chunk_index,
                    conflict_id,
                    center_chunk_line,
                    left,
                    center,
                    right,
                    left_gutter: if i == 0 { chunk_left_gutter } else { None },
                    right_gutter: if i == 0 { chunk_right_gutter } else { None },
                    unresolved_placeholder: placeholder,
                });
            }
        }

        let center_text = center_lines_for_hl.join("\n");
        (rows, center_text)
    }
}

fn split_lines_meta(text: &str) -> (Vec<String>, bool, bool) {
    if text.is_empty() {
        return (Vec::new(), false, false);
    }
    let uses_crlf = text.contains("\r\n");
    let trailing_newline = text.ends_with('\n');
    let normalized = text.replace("\r\n", "\n");
    let stripped = normalized.strip_suffix('\n').unwrap_or(&normalized);
    let lines = stripped.split('\n').map(str::to_string).collect();
    (lines, uses_crlf, trailing_newline)
}

pub fn join_lines_with_meta(lines: &[String], uses_crlf: bool, trailing_newline: bool) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let eol = if uses_crlf { "\r\n" } else { "\n" };
    let mut out = lines.join(eol);
    if trailing_newline {
        out.push_str(eol);
    }
    out
}

#[derive(Debug, Clone)]
struct SideHunk {
    base: Range<usize>,
    side: Range<usize>,
}

fn compute_side_hunks(base: &[String], side: &[String]) -> Vec<SideHunk> {
    let base_refs: Vec<&str> = base.iter().map(String::as_str).collect();
    let side_refs: Vec<&str> = side.iter().map(String::as_str).collect();
    let input = InternedInput::new(SliceTokens(&base_refs), SliceTokens(&side_refs));
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_lines(&input);

    diff.hunks()
        .map(|h| SideHunk {
            base: (h.before.start as usize)..(h.before.end as usize),
            side: (h.after.start as usize)..(h.after.end as usize),
        })
        .collect()
}

fn ranges_overlap_or_touch_insertion(a: &Range<usize>, b: &Range<usize>) -> bool {
    if a.is_empty() && b.is_empty() {
        a.start == b.start
    } else if a.is_empty() {
        a.start >= b.start && a.start <= b.end
    } else if b.is_empty() {
        b.start >= a.start && b.start <= a.end
    } else {
        a.start < b.end && b.start < a.end
    }
}

fn map_base_range_to_side(
    base_range: Range<usize>,
    hunks: &[SideHunk],
    side_len: usize,
) -> Range<usize> {
    let mut delta_before: isize = 0;
    let mut start_mapped: Option<usize> = None;
    let mut end_mapped: Option<usize> = None;

    for h in hunks {
        if h.base.end < base_range.start
            || (h.base.end == base_range.start && !h.base.is_empty())
        {
            delta_before += h.side.len() as isize - h.base.len() as isize;
            continue;
        }
        if h.base.start > base_range.end
            || (h.base.start == base_range.end && !h.base.is_empty())
        {
            break;
        }
        if start_mapped.is_none() {
            let s = if h.base.start < base_range.start {
                h.side.start
            } else {
                (base_range.start as isize + delta_before).max(0) as usize
            };
            start_mapped = Some(s.min(h.side.start));
        }
        let h_end = h.side.end;
        delta_before += h.side.len() as isize - h.base.len() as isize;
        let projected_end = (base_range.end as isize + delta_before).max(0) as usize;
        end_mapped = Some(h_end.max(projected_end));
    }

    let s = start_mapped
        .unwrap_or_else(|| (base_range.start as isize + delta_before).max(0) as usize)
        .min(side_len);
    let e = end_mapped
        .unwrap_or_else(|| (base_range.end as isize + delta_before).max(0) as usize)
        .min(side_len)
        .max(s);
    s..e
}

fn parse_marker_conflicts(working_text: &str) -> Merge3Document {
    let (lines, uses_crlf, trailing_newline) = split_lines_meta(working_text);
    let mut chunks = Vec::new();
    let mut ours_all = Vec::new();
    let mut theirs_all = Vec::new();
    let mut common_buf = Vec::new();
    let mut next_conflict_id = 0usize;
    let mut i = 0usize;

    let flush_common = |common_buf: &mut Vec<String>,
                        ours_all: &mut Vec<String>,
                        theirs_all: &mut Vec<String>,
                        chunks: &mut Vec<MergeChunk>| {
        if common_buf.is_empty() {
            return;
        }
        let block = std::mem::take(common_buf);
        let o_start = ours_all.len();
        let t_start = theirs_all.len();
        ours_all.extend(block.iter().cloned());
        theirs_all.extend(block.iter().cloned());
        chunks.push(MergeChunk {
            kind: MergeChunkKind::Common,
            base_lines: block.clone(),
            ours_lines: block.clone(),
            theirs_lines: block,
            custom_lines: None,
            ours_range: o_start..ours_all.len(),
            theirs_range: t_start..theirs_all.len(),
        });
    };

    while i < lines.len() {
        if lines[i].starts_with("<<<<<<<") {
            let mut ours_part = Vec::new();
            let mut base_part = Vec::new();
            let mut theirs_part = Vec::new();
            let mut state = 0u8;
            let mut j = i + 1;
            let mut closed = false;
            while j < lines.len() {
                if lines[j].starts_with("|||||||") && state == 0 {
                    state = 1;
                } else if lines[j].starts_with("=======") && state != 2 {
                    state = 2;
                } else if lines[j].starts_with(">>>>>>>") && state == 2 {
                    closed = true;
                    break;
                } else {
                    match state {
                        0 => ours_part.push(lines[j].clone()),
                        1 => base_part.push(lines[j].clone()),
                        _ => theirs_part.push(lines[j].clone()),
                    }
                }
                j += 1;
            }
            if closed {
                flush_common(&mut common_buf, &mut ours_all, &mut theirs_all, &mut chunks);
                let o_start = ours_all.len();
                let t_start = theirs_all.len();
                ours_all.extend(ours_part.iter().cloned());
                theirs_all.extend(theirs_part.iter().cloned());
                chunks.push(MergeChunk {
                    kind: MergeChunkKind::Conflict {
                        conflict_id: next_conflict_id,
                        resolution: ConflictResolution::Unresolved,
                        left_ignored: false,
                        right_ignored: false,
                    },
                    base_lines: base_part,
                    ours_lines: ours_part,
                    theirs_lines: theirs_part,
                    custom_lines: None,
                    ours_range: o_start..ours_all.len(),
                    theirs_range: t_start..theirs_all.len(),
                });
                next_conflict_id += 1;
                i = j + 1;
                continue;
            }
        }
        common_buf.push(lines[i].clone());
        i += 1;
    }
    flush_common(&mut common_buf, &mut ours_all, &mut theirs_all, &mut chunks);

    Merge3Document {
        chunks,
        ours_full_text: ours_all.join("\n"),
        theirs_full_text: theirs_all.join("\n"),
        uses_crlf,
        trailing_newline,
    }
}

pub fn compute_merge3(
    base_text: &str,
    ours_text: &str,
    theirs_text: &str,
    working_text: &str,
) -> Merge3Document {
    if ours_text.is_empty() && theirs_text.is_empty() && working_text.contains("<<<<<<<") {
        return parse_marker_conflicts(working_text);
    }

    let (base, base_crlf, base_tnl) = split_lines_meta(base_text);
    let (ours, ours_crlf, ours_tnl) = split_lines_meta(ours_text);
    let (theirs, theirs_crlf, theirs_tnl) = split_lines_meta(theirs_text);
    let (_, work_crlf, work_tnl) = split_lines_meta(working_text);

    let uses_crlf = work_crlf || ours_crlf || theirs_crlf || base_crlf;
    let trailing_newline = if !working_text.is_empty() {
        work_tnl
    } else if !ours_text.is_empty() {
        ours_tnl
    } else if !theirs_text.is_empty() {
        theirs_tnl
    } else {
        base_tnl
    };

    let ours_full_text = ours.join("\n");
    let theirs_full_text = theirs.join("\n");

    if base.is_empty() && !ours.is_empty() && !theirs.is_empty() {
        let hunks = compute_side_hunks(&ours, &theirs);
        let mut chunks = Vec::new();
        let mut o_cur = 0usize;
        let mut t_cur = 0usize;

        for (next_cid, h) in hunks.into_iter().enumerate() {
            if h.base.start > o_cur {
                let len = h.base.start - o_cur;
                chunks.push(MergeChunk {
                    kind: MergeChunkKind::Common,
                    base_lines: Vec::new(),
                    ours_lines: ours[o_cur..h.base.start].to_vec(),
                    theirs_lines: theirs[t_cur..t_cur + len].to_vec(),
                    custom_lines: None,
                    ours_range: o_cur..h.base.start,
                    theirs_range: t_cur..(t_cur + len),
                });
            }
            chunks.push(MergeChunk {
                kind: MergeChunkKind::Conflict {
                    conflict_id: next_cid,
                    resolution: ConflictResolution::Unresolved,
                    left_ignored: false,
                    right_ignored: false,
                },
                base_lines: Vec::new(),
                ours_lines: ours[h.base.clone()].to_vec(),
                theirs_lines: theirs[h.side.clone()].to_vec(),
                custom_lines: None,
                ours_range: h.base.clone(),
                theirs_range: h.side.clone(),
            });
            o_cur = h.base.end;
            t_cur = h.side.end;
        }
        if o_cur < ours.len() {
            let len = ours.len() - o_cur;
            chunks.push(MergeChunk {
                kind: MergeChunkKind::Common,
                base_lines: Vec::new(),
                ours_lines: ours[o_cur..].to_vec(),
                theirs_lines: theirs[t_cur..t_cur + len].to_vec(),
                custom_lines: None,
                ours_range: o_cur..ours.len(),
                theirs_range: t_cur..(t_cur + len),
            });
        }
        return Merge3Document {
            chunks,
            ours_full_text,
            theirs_full_text,
            uses_crlf,
            trailing_newline,
        };
    }

    let ours_hunks = compute_side_hunks(&base, &ours);
    let theirs_hunks = compute_side_hunks(&base, &theirs);

    #[derive(Debug, Clone)]
    struct MergedRegion {
        base: Range<usize>,
        has_ours: bool,
        has_theirs: bool,
    }

    let mut events: Vec<(Range<usize>, bool)> = Vec::new();
    for h in &ours_hunks {
        events.push((h.base.clone(), true));
    }
    for h in &theirs_hunks {
        events.push((h.base.clone(), false));
    }
    events.sort_by_key(|(r, is_ours)| (r.start, r.end, !*is_ours));

    let mut regions: Vec<MergedRegion> = Vec::new();
    for (r, is_ours) in events {
        if let Some(last) = regions.last_mut()
            && ranges_overlap_or_touch_insertion(&last.base, &r)
        {
            last.base.start = last.base.start.min(r.start);
            last.base.end = last.base.end.max(r.end);
            if is_ours {
                last.has_ours = true;
            } else {
                last.has_theirs = true;
            }
            continue;
        }
        regions.push(MergedRegion {
            base: r,
            has_ours: is_ours,
            has_theirs: !is_ours,
        });
    }

    let mut chunks = Vec::new();
    let mut b_cur = 0usize;
    let mut o_cur = 0usize;
    let mut t_cur = 0usize;
    let mut next_conflict_id = 0usize;

    for reg in regions {
        if reg.base.start > b_cur {
            let common_len = reg.base.start - b_cur;
            let b_slice = base[b_cur..reg.base.start].to_vec();
            let o_end = (o_cur + common_len).min(ours.len());
            let t_end = (t_cur + common_len).min(theirs.len());
            chunks.push(MergeChunk {
                kind: MergeChunkKind::Common,
                base_lines: b_slice,
                ours_lines: ours[o_cur..o_end].to_vec(),
                theirs_lines: theirs[t_cur..t_end].to_vec(),
                custom_lines: None,
                ours_range: o_cur..o_end,
                theirs_range: t_cur..t_end,
            });
            o_cur = o_end;
            t_cur = t_end;
        }

        let o_range = map_base_range_to_side(reg.base.clone(), &ours_hunks, ours.len());
        let t_range = map_base_range_to_side(reg.base.clone(), &theirs_hunks, theirs.len());
        let o_range = o_range.start.max(o_cur)..o_range.end.max(o_cur);
        let t_range = t_range.start.max(t_cur)..t_range.end.max(t_cur);

        let b_lines = base[reg.base.clone()].to_vec();
        let o_lines = ours[o_range.clone()].to_vec();
        let t_lines = theirs[t_range.clone()].to_vec();

        let kind = match (reg.has_ours, reg.has_theirs) {
            (true, false) => MergeChunkKind::OursOnly {
                state: NonConflictState::Pending,
            },
            (false, true) => MergeChunkKind::TheirsOnly {
                state: NonConflictState::Pending,
            },
            (true, true) => {
                if o_lines == t_lines {
                    MergeChunkKind::BothIdentical
                } else {
                    let id = next_conflict_id;
                    next_conflict_id += 1;
                    MergeChunkKind::Conflict {
                        conflict_id: id,
                        resolution: ConflictResolution::Unresolved,
                        left_ignored: false,
                        right_ignored: false,
                    }
                }
            }
            (false, false) => MergeChunkKind::Common,
        };

        chunks.push(MergeChunk {
            kind,
            base_lines: b_lines,
            ours_lines: o_lines,
            theirs_lines: t_lines,
            custom_lines: None,
            ours_range: o_range.clone(),
            theirs_range: t_range.clone(),
        });

        b_cur = reg.base.end;
        o_cur = o_range.end;
        t_cur = t_range.end;
    }

    if b_cur < base.len() || o_cur < ours.len() || t_cur < theirs.len() {
        let b_tail = base[b_cur..].to_vec();
        let o_tail = ours[o_cur..].to_vec();
        let t_tail = theirs[t_cur..].to_vec();
        chunks.push(MergeChunk {
            kind: MergeChunkKind::Common,
            base_lines: b_tail,
            ours_lines: o_tail,
            theirs_lines: t_tail,
            custom_lines: None,
            ours_range: o_cur..ours.len(),
            theirs_range: t_cur..theirs.len(),
        });
    }

    Merge3Document {
        chunks,
        ours_full_text,
        theirs_full_text,
        uses_crlf,
        trailing_newline,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_overlapping_changes_start_pending_and_apply_in_one_click() {
        let base = "a\nb\nc\nd\n";
        let ours = "A_OURS\nb\nc\nd\n";
        let theirs = "a\nb\nc\nD_THEIRS\n";

        let mut doc = compute_merge3(base, ours, theirs, "");
        assert_eq!(doc.conflict_count(), 0);
        assert_eq!(doc.pending_non_conflicting_count(), 2);
        // Before applying non-conflicting changes, Center holds Base (JetBrains behavior!)
        assert_eq!(doc.assemble_result(), base);

        let applied = doc.apply_all_non_conflicting();
        assert_eq!(applied, 2);
        assert_eq!(doc.pending_non_conflicting_count(), 0);
        assert_eq!(doc.assemble_result(), "A_OURS\nb\nc\nD_THEIRS\n");
    }

    #[test]
    fn identical_changes_auto_merge_without_conflict() {
        let base = "a\nb\nc\n";
        let ours = "a\nB_SAME\nc\n";
        let theirs = "a\nB_SAME\nc\n";

        let doc = compute_merge3(base, ours, theirs, "");
        assert_eq!(doc.conflict_count(), 0);
        assert_eq!(doc.assemble_result(), "a\nB_SAME\nc\n");
    }

    #[test]
    fn conflict_gutter_left_then_right_combines_both_in_click_order() {
        let base = "header\r\ntimeout = 10\r\nfooter\r\n";
        let ours = "header\r\ntimeout = 30\r\nfooter\r\n";
        let theirs = "header\r\ntimeout = 60\r\nfooter\r\n";

        let mut doc = compute_merge3(base, ours, theirs, "");
        assert_eq!(doc.conflict_count(), 1);
        assert_eq!(doc.unresolved_count(), 1);
        assert!(doc.uses_crlf);

        let conflict_chunk_idx = doc
            .chunks
            .iter()
            .position(|c| c.conflict_id() == Some(0))
            .unwrap();

        // Click `»` (Left) then `«` (Right) -> Left + Right!
        doc.apply_left_chunk(conflict_chunk_idx);
        assert_eq!(doc.assemble_result(), "header\r\ntimeout = 30\r\nfooter\r\n");
        doc.apply_right_chunk(conflict_chunk_idx);
        assert_eq!(
            doc.assemble_result(),
            "header\r\ntimeout = 30\r\ntimeout = 60\r\nfooter\r\n"
        );

        // Reset, then click `«` (Right) then `»` (Left) -> Right + Left!
        doc.resolve_conflict(0, ConflictResolution::Unresolved);
        doc.apply_right_chunk(conflict_chunk_idx);
        doc.apply_left_chunk(conflict_chunk_idx);
        assert_eq!(
            doc.assemble_result(),
            "header\r\ntimeout = 60\r\ntimeout = 30\r\nfooter\r\n"
        );

        // Ignore Left removes Left while keeping Right!
        doc.ignore_left_chunk(conflict_chunk_idx);
        assert_eq!(doc.assemble_result(), "header\r\ntimeout = 60\r\nfooter\r\n");
    }

    #[test]
    fn add_add_conflict_aligns_shared_lines() {
        let ours = "import a\nfn main() { 1 }\n";
        let theirs = "import a\nfn main() { 2 }\n";
        let mut doc = compute_merge3("", ours, theirs, "");
        assert_eq!(doc.conflict_count(), 1);
        doc.resolve_conflict(0, ConflictResolution::AcceptedTheirs);
        assert_eq!(doc.assemble_result(), "import a\nfn main() { 2 }\n");
    }

    #[test]
    fn marker_fallback_parses_standard_git_conflict_file() {
        let raw = "top\n<<<<<<< HEAD\nours_line\n=======\ntheirs_line\n>>>>>>> feat\nbottom\n";
        let mut doc = compute_merge3("", "", "", raw);
        assert_eq!(doc.conflict_count(), 1);
        assert_eq!(doc.unresolved_count(), 1);
        doc.resolve_conflict(0, ConflictResolution::AcceptedBothOursFirst);
        assert_eq!(
            doc.assemble_result(),
            "top\nours_line\ntheirs_line\nbottom\n"
        );
    }

    #[test]
    fn adjacent_non_overlapping_edits_do_not_false_conflict() {
        let base = "line1\nline2\nline3\n";
        let ours = "LINE1\nline2\nline3\n";
        let theirs = "line1\nLINE2\nline3\n";
        let mut doc = compute_merge3(base, ours, theirs, "");
        assert_eq!(doc.conflict_count(), 0);
        doc.apply_all_non_conflicting();
        assert_eq!(doc.assemble_result(), "LINE1\nLINE2\nline3\n");
    }

    #[test]
    fn direct_center_manual_edit_resolves_conflict_and_supports_common_chunks() {
        let base = "header\r\nval = 1\r\nfooter\r\n";
        let ours = "header\r\nval = 2\r\nfooter\r\n";
        let theirs = "header\r\nval = 3\r\nfooter\r\n";
        let mut doc = compute_merge3(base, ours, theirs, "");
        assert_eq!(doc.unresolved_count(), 1);

        let conflict_idx = doc
            .chunks
            .iter()
            .position(|c| c.conflict_id() == Some(0))
            .unwrap();
        assert!(doc.set_chunk_manual_lines(
            conflict_idx,
            vec!["val = 23".to_string(), "extra = true".to_string()],
        ));
        assert_eq!(doc.unresolved_count(), 0);
        assert_eq!(
            doc.assemble_result(),
            "header\r\nval = 23\r\nextra = true\r\nfooter\r\n"
        );

        // Editing a Common chunk directly also updates assembled output.
        assert!(doc.set_chunk_manual_lines(0, vec!["// custom header".to_string()]));
        assert_eq!(
            doc.assemble_result(),
            "// custom header\r\nval = 23\r\nextra = true\r\nfooter\r\n"
        );

        // Resetting conflict restores unresolved state.
        assert!(doc.resolve_conflict(0, ConflictResolution::Unresolved));
        assert_eq!(doc.unresolved_count(), 1);
    }
}
