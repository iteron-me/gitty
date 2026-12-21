//! Crisp 16x16 optically-centered vector SVG icons rendered via GPUI `svg().data(...)`.
//! All paths sit cleanly within `[2.5..13.5]` with bold `1.6px` strokes for sharp legibility at 15px.

pub const TREE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M3 3v9.5h3.5"/><path d="M3 7.5h3.5"/><path d="M8.5 3.5h5"/><path d="M8.5 7.5h5"/><path d="M8.5 12.5h5"/></svg>"##;

pub const LIST: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M2.5 3.8h11"/><path d="M2.5 8h11"/><path d="M2.5 12.2h11"/></svg>"##;

pub const EXPAND_ALL: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 6.2L8 2.8l3.5 3.4"/><path d="M4.5 9.8L8 13.2l3.5-3.4"/></svg>"##;

pub const COLLAPSE_ALL: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 3L8 6.4 11.5 3"/><path d="M4.5 13L8 9.6 11.5 13"/></svg>"##;

pub const REFRESH: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M13 8a5 5 0 1 1-1.4-3.5"/><path d="M13 3v2.8h-2.8"/></svg>"##;

pub const ROLLBACK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M5.5 4L2.8 6.7l2.7 2.7"/><path d="M3.2 6.7h6a3.4 3.4 0 1 1 0 6.3H6.5"/></svg>"##;

pub const REVERT_HUNK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M4 4l4 4-4 4"/><path d="M8.8 4l4 4-4 4"/></svg>"##;

pub const ARROW_UP: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M8 12.5V3.5"/><path d="M4.2 7.2L8 3.5l3.8 3.7"/></svg>"##;

pub const ARROW_DOWN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M8 3.5v9"/><path d="M4.2 8.8L8 12.5l3.8-3.7"/></svg>"##;

pub const ARROW_LEFT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M12.5 8h-9"/><path d="M7.2 4.2L3.5 8l3.7 3.8"/></svg>"##;

pub const ARROW_RIGHT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 8h9"/><path d="M8.8 4.2L12.5 8l-3.7 3.8"/></svg>"##;

pub const SIDE_BY_SIDE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="2.8" width="12" height="10.4" rx="1.6"/><path d="M8 2.8v10.4"/></svg>"##;

pub const UNIFIED: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="2.8" width="12" height="10.4" rx="1.6"/><path d="M4.8 6.2h6.4"/><path d="M4.8 9.8h6.4"/></svg>"##;

pub const FOLD: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M2.5 8h11"/><path d="M5.5 3.2L8 5.8l2.5-2.6"/><path d="M5.5 12.8L8 10.2l2.5 2.6"/></svg>"##;

pub const WHITESPACE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M9.5 3v10"/><path d="M12.2 3v10"/><path d="M9.5 3H6.8a2.5 2.5 0 0 0 0 5h2.7"/></svg>"##;

pub const SEARCH: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><circle cx="7" cy="7" r="4.2"/><path d="M10.2 10.2l3.1 3.1"/></svg>"##;

pub const MAXIMIZE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M9.5 2.8h3.7v3.7"/><path d="M13.2 2.8L9 7"/><path d="M6.5 13.2H2.8V9.5"/><path d="M2.8 13.2L7 9"/></svg>"##;

pub const RESTORE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M13.2 6.5H9.5V2.8"/><path d="M9.5 6.5L13.5 2.5"/><path d="M2.8 9.5h3.7v3.7"/><path d="M6.5 9.5L2.5 13.5"/></svg>"##;

// Android Studio / JetBrains diagonal VCS arrows: Pull (↙) & Push (↗)
pub const PULL: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M12.2 3.8L4 12"/><path d="M9.8 12H4V6.2"/></svg>"##;

pub const PUSH: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M3.8 12.2L12 4"/><path d="M6.2 4H12v5.8"/></svg>"##;

pub const GIT_GRAPH: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><circle cx="5.2" cy="4.4" r="2.1"/><circle cx="11" cy="5.8" r="2.1"/><path d="M5.2 6.5v6.7"/><path d="M11 7.9v0.7a2.2 2.2 0 0 1-2.2 2.2H5.2"/></svg>"##;

pub const TERMINAL: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="3" width="12" height="10" rx="1.8"/><path d="M5 6.2l2.2 1.8L5 9.8"/><path d="M8.5 9.8h2.6"/></svg>"##;

pub const BRANCH: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><circle cx="4.5" cy="3.5" r="1.5"/><circle cx="11.5" cy="5" r="1.5"/><circle cx="4.5" cy="12.5" r="1.5"/><path d="M4.5 5v6"/><path d="M11.5 6.5c0 2.8-2 3.5-7 3.5"/></svg>"##;

pub const SAVE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M3 2.8h8.2l2.3 2.2v8.2H3z"/><path d="M5.5 2.8v3.4h4.5V2.8"/><path d="M5.2 13.2V9.5h5.6v3.7"/></svg>"##;

pub const CLOSE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M4 4l8 8"/><path d="M12 4l-8 8"/></svg>"##;

pub const CHEVRON_RIGHT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M6 3.8L10.4 8 6 12.2"/></svg>"##;

pub const CHEVRON_DOWN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M3.8 6L8 10.4 12.2 6"/></svg>"##;

pub const EXTERNAL_OPEN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M9.5 2.8h3.7v3.7"/><path d="M13.2 2.8L7.5 8.5"/><path d="M11.8 9.2v3a1 1 0 0 1-1 1H3.8a1 1 0 0 1-1-1V5.2a1 1 0 0 1 1-1h3"/></svg>"##;

pub const QUICK_LOOK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M1.8 8s2.4-4.2 6.2-4.2S14.2 8 14.2 8s-2.4 4.2-6.2 4.2S1.8 8 1.8 8z"/><circle cx="8" cy="8" r="1.9"/></svg>"##;

pub const SIDEBAR: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="2.8" width="12" height="10.4" rx="1.6"/><path d="M6 2.8v10.4"/></svg>"##;

pub const STASH: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M2.5 9.2v2.8a1.4 1.4 0 0 0 1.4 1.4h8.2a1.4 1.4 0 0 0 1.4-1.4V9.2"/><path d="M8 2.6v6.8"/><path d="M5.2 6.8L8 9.6l2.8-2.8"/></svg>"##;

pub const BLAME: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><circle cx="5.2" cy="5.2" r="2.2"/><path d="M2.2 12.6c.4-2 1.6-3 3-3s2.6 1 3 3"/><path d="M10.2 5.2h3.6"/><path d="M10.2 8.5h3.6"/><path d="M10.2 11.8h2.6"/></svg>"##;

pub const ADD_VCS: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M8 3.2v9.6"/><path d="M3.2 8h9.6"/></svg>"##;

pub const TRASH: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M2.8 4.4h10.4"/><path d="M6 4.4V3a1 1 0 0 1 1-1h2a1 1 0 0 1 1 1v1.4"/><path d="M4.2 4.4l.6 8.2a1.2 1.2 0 0 0 1.2 1.1h4a1.2 1.2 0 0 0 1.2-1.1l.6-8.2"/></svg>"##;

pub const COPY: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="5.4" y="5.4" width="8" height="8" rx="1.4"/><path d="M10.6 5.4V3.8A1.4 1.4 0 0 0 9.2 2.4H3.8A1.4 1.4 0 0 0 2.4 3.8v5.4a1.4 1.4 0 0 0 1.4 1.4h1.6"/></svg>"##;

pub const COMMENT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M2.6 4.2A1.6 1.6 0 0 1 4.2 2.6h7.6a1.6 1.6 0 0 1 1.6 1.6v5.6a1.6 1.6 0 0 1-1.6 1.6H6.6L3.4 13.6v-2.2H4.2a1.6 1.6 0 0 1-1.6-1.6z"/></svg>"##;

pub const COMMENT_ADD: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M2.6 4.2A1.6 1.6 0 0 1 4.2 2.6h7.6a1.6 1.6 0 0 1 1.6 1.6v5.6a1.6 1.6 0 0 1-1.6 1.6H6.6L3.4 13.6v-2.2H4.2a1.6 1.6 0 0 1-1.6-1.6z"/><path d="M8 5.2v3.6M6.2 7h3.6"/></svg>"##;

pub const CIRCLE_EMPTY: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5"><circle cx="8" cy="8" r="5.4"/></svg>"##;

pub const SEND: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M13.6 2.6L7.4 8.8"/><path d="M13.6 2.6L9.6 13.4l-2.2-4.6-4.6-2.2z"/></svg>"##;

pub const CHECK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3.2 8.4l3.1 3.1 6.5-6.8"/></svg>"##;

pub const FILTER: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M2.5 3.5h11l-4.2 4.8v4.2l-2.6 1.2V8.3z"/></svg>"##;

pub const EDIT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M10.8 2.8l2.4 2.4-7.6 7.6H3.2v-2.4z"/><path d="M9.2 4.4l2.4 2.4"/></svg>"##;

pub const SPARKLES: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M6.8 2.2l1.1 3.1 3.1 1.1-3.1 1.1-1.1 3.1-1.1-3.1-3.1-1.1 3.1-1.1z"/><path d="M12.2 9.2l.55 1.55 1.55.55-1.55.55-.55 1.55-.55-1.55-1.55-.55 1.55-.55z"/></svg>"##;

pub const THEME_LIGHT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"><circle cx="8" cy="8" r="3"/><path d="M8 2v1.6M8 12.4V14M2 8h1.6M12.4 8H14M3.8 3.8l1.1 1.1M11.1 11.1l1.1 1.1M12.2 3.8l-1.1 1.1M4.9 11.1l-1.1 1.1"/></svg>"##;

pub const THEME_DARK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M13 9.6A5.2 5.2 0 1 1 6.4 3a4.2 4.2 0 0 0 6.6 6.6z"/></svg>"##;

pub const THEME_SYSTEM: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="8" r="5.3"/><path d="M8 2.7v10.6a5.3 5.3 0 0 0 0-10.6z" fill="currentColor" stroke="none"/></svg>"##;

pub const HISTORY: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M2.6 8a5.4 5.4 0 1 0 1.4-3.7L2.4 5.9"/><path d="M2.4 2.8v3.1h3.1"/><path d="M8 5v3.2l2.1 1.3"/></svg>"##;

pub const PIN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M9.6 2.6l3.8 3.8-1.4 1.4-1.2-.5-2.6 2.6.5 1.5-1.1 1.1-2.7-2.7-2.4 2.4"/><path d="M5.4 10.6L2.7 7.9l1.1-1.1 1.5.5 2.6-2.6-.5-1.2 1.4-1.4"/></svg>"##;

pub const MERGE_APPLY_LEFT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 4.2L7.3 8l-3.8 3.8"/><path d="M8.5 4.2L12.3 8l-3.8 3.8"/></svg>"##;

pub const MERGE_APPLY_RIGHT: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M12.5 4.2L8.7 8l3.8 3.8"/><path d="M7.5 4.2L3.7 8l3.8 3.8"/></svg>"##;

pub const MERGE_NON_CONFLICTING: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M1 4.6L3.8 8 1 11.4"/><path d="M4.5 4.6L7.3 8l-2.8 3.4"/><path d="M10 2.6v10.8"/><path d="M15.5 4.6L12.7 8l2.8 3.4"/><path d="M19 4.6L16.2 8 19 11.4"/></svg>"##;

pub const TAG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M2.6 8.2V3.6a1 1 0 0 1 1-1h4.6l5.4 5.4a1.1 1.1 0 0 1 0 1.6l-4 4a1.1 1.1 0 0 1-1.6 0z"/><circle cx="5.8" cy="5.8" r="1.1" fill="currentColor" stroke="none"/></svg>"##;

pub const CHERRY_PICK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><circle cx="5.2" cy="11.2" r="2.2"/><circle cx="11" cy="10.4" r="2.2"/><path d="M5.6 9C6.2 6.2 7.8 4.4 9.8 2.8"/><path d="M10.6 8.2C10.3 6.2 9.8 4.6 9.8 2.8"/><path d="M9.8 2.8c1.5.1 2.7.8 3.4 1.8"/></svg>"##;

pub const SPINNER: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><circle cx="8" cy="8" r="5.5" stroke-opacity="0.22"/><path d="M8 2.5A5.5 5.5 0 0 1 13.5 8"/></svg>"##;

// ─── File Tree Folder & File-Type Icons (16x16 JetBrains style) ──────────────

pub const FOLDER: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M2 4.2A1.2 1.2 0 0 1 3.2 3h3.1l1.4 1.5h5.1A1.2 1.2 0 0 1 14 5.7v6.1a1.2 1.2 0 0 1-1.2 1.2H3.2A1.2 1.2 0 0 1 2 11.8z"/></svg>"##;

pub const FOLDER_OPEN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M2 11.8V4.2A1.2 1.2 0 0 1 3.2 3h3l1.4 1.5h4.2a1.2 1.2 0 0 1 1.2 1.2v1"/><path d="M2.2 11.8l1.3-4.6A1 1 0 0 1 4.5 6.5h9.2a.8.8 0 0 1 .8 1l-1.2 4.3a1.1 1.1 0 0 1-1.1.9H3.1a1 1 0 0 1-.9-.9z"/></svg>"##;

pub const FILE_KOTLIN: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M3 2.8h10L8 8l5 5.2H3z"/><path d="M3 8l5-5.2"/></svg>"##;

pub const FILE_JAVA: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 6.5h7v3.6a3.5 3.5 0 0 1-7 0z"/><path d="M10.5 7.3h1.4a1.4 1.4 0 0 1 0 2.8h-1.4"/><path d="M5.5 3.8c0-.9.8-1.1.8-1.8"/><path d="M8.2 3.8c0-.9.8-1.1.8-1.8"/><path d="M3 13.5h8.5"/></svg>"##;

pub const FILE_XML: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M5.2 4.5L2.2 8l3 3.5"/><path d="M10.8 4.5L13.8 8l-3 3.5"/><path d="M9.1 3.5L6.9 12.5"/></svg>"##;

pub const FILE_GRADLE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="8" r="2.2"/><path d="M8 2.4v1.8M8 11.8v1.8M2.4 8h1.8M11.8 8h1.8M4 4l1.3 1.3M10.7 10.7L12 12M12 4l-1.3 1.3M5.3 10.7L4 12"/></svg>"##;

pub const FILE_IMAGE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><rect x="2.2" y="2.8" width="11.6" height="10.4" rx="1.6"/><circle cx="5.8" cy="6.2" r="1.1"/><path d="M2.6 11.4l3.2-3 2.5 2.2 2.1-2 3 2.8"/></svg>"##;

pub const FILE_VIDEO: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><rect x="2.2" y="3" width="11.6" height="10" rx="1.6"/><path d="M6.6 5.8L10.6 8l-4 2.2z"/></svg>"##;

pub const FILE_JSON: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M5.8 3C4.4 3 4.2 3.8 4.2 5v1.6c0 .8-.4 1.4-1.2 1.4.8 0 1.2.6 1.2 1.4V11c0 1.2.2 2 1.6 2"/><path d="M10.2 3c1.4 0 1.6.8 1.6 2v1.6c0 .8.4 1.4 1.2 1.4-.8 0-1.2.6-1.2 1.4V11c0 1.2-.2 2-1.6 2"/></svg>"##;

pub const FILE_CONFIG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"><path d="M2.5 4.5h11M2.5 8h11M2.5 11.5h11"/><circle cx="5.5" cy="4.5" r="1.4" fill="currentColor"/><circle cx="10.5" cy="8" r="1.4" fill="currentColor"/><circle cx="6.5" cy="11.5" r="1.4" fill="currentColor"/></svg>"##;

pub const FILE_DOC: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M4 2.5h5.2L12.5 5.8v7.7a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-10a1 1 0 0 1 1-1z"/><path d="M9 2.5v3.5h3.5"/><path d="M5.5 8.5h5M5.5 11h3.5"/></svg>"##;

pub const FILE_CODE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M4 2.5h5.2L12.5 5.8v7.7a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-10a1 1 0 0 1 1-1z"/><path d="M9 2.5v3.5h3.5"/><path d="M6.4 8.4L5 9.8l1.4 1.4"/><path d="M9.6 8.4L11 9.8l-1.4 1.4"/></svg>"##;

pub const FILE_GENERIC: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M4 2.5h5.2L12.5 5.8v7.7a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-10a1 1 0 0 1 1-1z"/><path d="M9 2.5v3.5h3.5"/></svg>"##;
