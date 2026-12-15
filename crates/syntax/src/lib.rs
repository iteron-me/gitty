use std::ops::Range;
use std::path::Path;

use tree_sitter::{Language, Node, Parser};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Plain,
    Keyword,
    String,
    Comment,
    DocComment,
    Function,
    Number,
    Type,
    Constant,
    Attribute,
    Tag,
    Operator,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightSpan {
    pub range: Range<usize>,
    pub kind: TokenKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxLanguage {
    Kotlin,
    Java,
    Groovy,
    Xml,
    Properties,
    Rust,
    TypeScript,
    Tsx,
    JavaScript,
    Json,
    Yaml,
    Toml,
    Markdown,
    Swift,
    Python,
    Shell,
}

impl SyntaxLanguage {
    pub fn from_path(path: &str) -> Option<Self> {
        let p = Path::new(path);
        let file_name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        if file_name == "cargo.lock" || file_name == "podfile" {
            return Some(Self::Toml);
        }
        if file_name == "makefile" || file_name.ends_with(".zsh") || file_name.ends_with(".bashrc")
        {
            return Some(Self::Shell);
        }
        if file_name.ends_with(".gradle.kts") {
            return Some(Self::Kotlin);
        }
        if file_name.ends_with(".gradle") {
            return Some(Self::Groovy);
        }
        if matches!(
            file_name.as_str(),
            ".gitignore" | ".gitattributes" | ".editorconfig" | ".env"
        ) || file_name.starts_with(".env.")
        {
            return Some(Self::Properties);
        }

        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        match ext.as_str() {
            "kt" | "kts" => Some(Self::Kotlin),
            "java" => Some(Self::Java),
            "groovy" | "gradle" => Some(Self::Groovy),
            "xml" | "svg" | "plist" | "xhtml" | "html" | "htm" | "iml" | "xsd" | "xsl" => {
                Some(Self::Xml)
            }
            "properties" | "pro" | "ini" | "cfg" | "conf" | "env" => Some(Self::Properties),
            "rs" => Some(Self::Rust),
            "ts" | "mts" | "cts" => Some(Self::TypeScript),
            "tsx" => Some(Self::Tsx),
            "js" | "jsx" | "mjs" | "cjs" => Some(Self::JavaScript),
            "json" | "jsonc" => Some(Self::Json),
            "yml" | "yaml" => Some(Self::Yaml),
            "toml" => Some(Self::Toml),
            "md" | "markdown" | "mdx" => Some(Self::Markdown),
            "swift" => Some(Self::Swift),
            "py" | "pyi" => Some(Self::Python),
            "sh" | "bash" | "zsh" => Some(Self::Shell),
            _ => None,
        }
    }

    fn ts_language(self) -> Option<Language> {
        Some(match self {
            Self::Kotlin => tree_sitter_kotlin_ng::LANGUAGE.into(),
            Self::Java => tree_sitter_java::LANGUAGE.into(),
            Self::Xml => tree_sitter_xml::LANGUAGE_XML.into(),
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Self::Json => tree_sitter_json::LANGUAGE.into(),
            Self::Yaml => tree_sitter_yaml::LANGUAGE.into(),
            Self::Toml => tree_sitter_toml_ng::LANGUAGE.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::Groovy
            | Self::Properties
            | Self::TypeScript
            | Self::Tsx
            | Self::Swift
            | Self::Markdown
            | Self::Shell => return None,
        })
    }
}

/// Per-line highlight spans (indexed by 0-based line index).
pub type FileHighlights = Vec<Vec<HighlightSpan>>;

/// Compute syntax highlights for every line of `source`.
/// Designed to be run on background threads; never panics.
pub fn highlight_file(path: &str, source: &str) -> FileHighlights {
    let line_offsets = compute_line_offsets(source);
    let mut lines: FileHighlights = vec![Vec::new(); line_offsets.len()];

    if source.is_empty() || source.len() > 2 * 1024 * 1024 {
        return lines;
    }

    let Some(lang) = SyntaxLanguage::from_path(path) else {
        return lines;
    };

    match lang {
        SyntaxLanguage::Groovy => {
            highlight_groovy(source, &line_offsets, &mut lines);
            return lines;
        }
        SyntaxLanguage::Properties => {
            highlight_properties(source, &line_offsets, &mut lines);
            return lines;
        }
        SyntaxLanguage::TypeScript | SyntaxLanguage::Tsx => {
            highlight_c_style(source, TS_KEYWORDS, &line_offsets, &mut lines);
            return lines;
        }
        SyntaxLanguage::Swift => {
            highlight_c_style(source, SWIFT_KEYWORDS, &line_offsets, &mut lines);
            return lines;
        }
        SyntaxLanguage::Markdown => {
            highlight_markdown(source, &line_offsets, &mut lines);
            return lines;
        }
        SyntaxLanguage::Shell => {
            highlight_shell(source, &line_offsets, &mut lines);
            return lines;
        }
        _ => {}
    }

    let Some(ts_lang) = lang.ts_language() else {
        return lines;
    };

    let mut parser = Parser::new();
    if parser.set_language(&ts_lang).is_err() {
        return lines;
    }
    let Some(tree) = parser.parse(source, None) else {
        return lines;
    };

    let mut cursor = tree.walk();
    walk_tree(lang, source, &mut cursor, &line_offsets, &mut lines);

    for line_spans in &mut lines {
        line_spans.sort_by_key(|s| s.range.start);
        dedup_overlapping(line_spans);
    }

    lines
}

/// Returns `(start_byte, display_len)` for each line in `source`.
fn compute_line_offsets(source: &str) -> Vec<(usize, usize)> {
    if source.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let bytes = source.as_bytes();
    let mut start = 0usize;
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            let end = if idx > start && bytes[idx - 1] == b'\r' {
                idx - 1
            } else {
                idx
            };
            out.push((start, end - start));
            start = idx + 1;
        }
    }
    if start < source.len() {
        let end = if bytes[source.len() - 1] == b'\r' {
            source.len() - 1
        } else {
            source.len()
        };
        out.push((start, end.saturating_sub(start)));
    }
    out
}

fn push_span_across_lines(
    range: Range<usize>,
    kind: TokenKind,
    line_offsets: &[(usize, usize)],
    lines: &mut FileHighlights,
) {
    if kind == TokenKind::Plain || range.is_empty() || line_offsets.is_empty() {
        return;
    }

    let start_line = match line_offsets.binary_search_by_key(&range.start, |&(s, _)| s) {
        Ok(i) => i,
        Err(i) => i.saturating_sub(1),
    };

    for (line_idx, &(line_start, line_len)) in line_offsets.iter().enumerate().skip(start_line) {
        let line_end = line_start + line_len;
        if line_start >= range.end {
            break;
        }
        let s = range.start.max(line_start);
        let e = range.end.min(line_end);
        if s < e {
            lines[line_idx].push(HighlightSpan {
                range: (s - line_start)..(e - line_start),
                kind,
            });
        }
    }
}

fn walk_tree(
    lang: SyntaxLanguage,
    source: &str,
    cursor: &mut tree_sitter::TreeCursor<'_>,
    line_offsets: &[(usize, usize)],
    lines: &mut FileHighlights,
) {
    let mut reached_root = false;
    while !reached_root {
        let node = cursor.node();
        let whole_token = classify_whole_node(lang, node, source);

        if let Some(kind) = whole_token {
            push_span_across_lines(node.start_byte()..node.end_byte(), kind, line_offsets, lines);
        } else if lang == SyntaxLanguage::Xml
            && node.kind() == "Name"
            && node
                .parent()
                .is_some_and(|p| matches!(p.kind(), "Attribute" | "PseudoAtt"))
        {
            // Android Studio XML style: split `android:layout_width` into namespace prefix + attr name
            let text = node.utf8_text(source.as_bytes()).unwrap_or("");
            let start = node.start_byte();
            let end = node.end_byte();
            if let Some(colon) = text.find(':') {
                push_span_across_lines(
                    start..(start + colon + 1),
                    TokenKind::Constant,
                    line_offsets,
                    lines,
                );
                if start + colon + 1 < end {
                    push_span_across_lines(
                        (start + colon + 1)..end,
                        TokenKind::Type,
                        line_offsets,
                        lines,
                    );
                }
            } else {
                push_span_across_lines(start..end, TokenKind::Type, line_offsets, lines);
            }
        } else if node.child_count() == 0 {
            let kind = classify_leaf(lang, node, source);
            push_span_across_lines(node.start_byte()..node.end_byte(), kind, line_offsets, lines);
        } else if cursor.goto_first_child() {
            continue;
        }

        // Advance to next sibling or backtrack
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                reached_root = true;
                break;
            }
        }
    }
}

/// Some compound nodes (strings, comments, annotations, markdown headings) should be colored as a unit.
fn classify_whole_node(lang: SyntaxLanguage, node: Node<'_>, source: &str) -> Option<TokenKind> {
    let k = node.kind();
    if k.eq_ignore_ascii_case("comment") || k.to_ascii_lowercase().contains("comment") {
        let text = node.utf8_text(source.as_bytes()).unwrap_or("");
        if text.starts_with("/**") || text.starts_with("///") || text.starts_with("//!") {
            return Some(TokenKind::DocComment);
        }
        return Some(TokenKind::Comment);
    }

    if matches!(
        k,
        "string_literal"
            | "raw_string_literal"
            | "char_literal"
            | "interpreted_string_literal"
            | "line_string_literal"
            | "multi_line_string_literal"
            | "multiline_string_literal"
            | "character_literal"
            | "string"
            | "single_quote_scalar"
            | "double_quote_scalar"
            | "template_string"
            | "raw_string"
            | "att_value"
            | "AttValue"
            | "PseudoAttValue"
            | "EntityValue"
            | "SystemLiteral"
            | "PubidLiteral"
            | "EncName"
    ) {
        // For JSON/YAML/TOML, don't color object keys as plain strings; let parent classify them.
        if matches!(
            lang,
            SyntaxLanguage::Json | SyntaxLanguage::Yaml | SyntaxLanguage::Toml
        ) && let Some(parent) = node.parent()
            && matches!(parent.kind(), "pair" | "block_mapping_pair")
            && parent.child(0).is_some_and(|c| c.id() == node.id())
        {
            return Some(TokenKind::Constant);
        }
        return Some(TokenKind::String);
    }

    if lang == SyntaxLanguage::Xml {
        if matches!(k, "EntityRef" | "CharRef" | "PEReference") {
            return Some(TokenKind::Constant);
        }
        if k == "VersionNum" {
            return Some(TokenKind::Number);
        }
        if k == "CData" {
            return Some(TokenKind::String);
        }
    }

    if matches!(
        k,
        "attribute_item"
            | "inner_attribute_item"
            | "annotation"
            | "marker_annotation"
            | "decorator"
            | "attribute"
    ) && !matches!(lang, SyntaxLanguage::Xml)
    {
        return Some(TokenKind::Attribute);
    }

    if lang == SyntaxLanguage::Markdown {
        if k.contains("heading") {
            return Some(TokenKind::Keyword);
        }
        if k.contains("code_span") || k.contains("fenced_code_block") {
            return Some(TokenKind::String);
        }
        if k.contains("link") {
            return Some(TokenKind::Function);
        }
    }

    None
}

fn classify_leaf(lang: SyntaxLanguage, node: Node<'_>, source: &str) -> TokenKind {
    let k = node.kind();
    let text = node.utf8_text(source.as_bytes()).unwrap_or("");
    if text.is_empty() {
        return TokenKind::Plain;
    }

    if !node.is_named() {
        if lang == SyntaxLanguage::Xml {
            if matches!(text, "<" | ">" | "</" | "/>" | "<?" | "?>" | "<!" | "]]>") {
                return TokenKind::Tag;
            }
            if matches!(text, "xml" | "DOCTYPE" | "ELEMENT" | "ATTLIST" | "ENTITY") {
                return TokenKind::Tag;
            }
            if matches!(text, "version" | "encoding" | "standalone") {
                return TokenKind::Type;
            }
            if text == "=" {
                return TokenKind::Operator;
            }
            return TokenKind::Plain;
        }
        // Unnamed tokens are either keywords (alphabetic) or punctuation/operators.
        if text
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '@' || c == '#')
        {
            return TokenKind::Keyword;
        }
        return TokenKind::Plain;
    }

    // Named leaf nodes
    if k.to_ascii_lowercase().contains("comment") {
        if text.starts_with("///") || text.starts_with("/**") || text.starts_with("//!") {
            return TokenKind::DocComment;
        }
        return TokenKind::Comment;
    }

    if k.contains("string") || k.contains("char_literal") || k == "escape_sequence" {
        return TokenKind::String;
    }

    if k.contains("number")
        || k.contains("integer")
        || k.contains("float")
        || k.contains("hex_literal")
        || matches!(
            k,
            "local_date"
                | "offset_date_time"
                | "real_literal"
                | "long_literal"
                | "unsigned_literal"
                | "bin_literal"
        )
    {
        return TokenKind::Number;
    }

    if matches!(
        k,
        "boolean_literal"
            | "true"
            | "false"
            | "null"
            | "none"
            | "nil"
            | "self"
            | "super"
            | "this"
            | "crate"
            | "mutable_specifier"
            | "visibility_modifier"
            | "storage_class"
            | "type_qualifier"
    ) {
        return TokenKind::Keyword;
    }

    if matches!(
        k,
        "type_identifier"
            | "primitive_type"
            | "integral_type"
            | "floating_point_type"
            | "void_type"
            | "predefined_type"
            | "builtin_type"
    ) {
        return TokenKind::Type;
    }

    if lang == SyntaxLanguage::Xml {
        if k == "Name" || k == "tag_name" || k == "PITarget" {
            if let Some(parent) = node.parent()
                && matches!(parent.kind(), "Attribute" | "PseudoAtt" | "AttDef")
            {
                return TokenKind::Type;
            }
            return TokenKind::Tag;
        }
        if k == "AttValue" || k == "EncName" || k == "CData" {
            return TokenKind::String;
        }
        if k == "VersionNum" {
            return TokenKind::Number;
        }
        if matches!(k, "EntityRef" | "CharRef" | "PEReference") {
            return TokenKind::Constant;
        }
        if k == "CDStart" {
            return TokenKind::Keyword;
        }
    }

    if lang == SyntaxLanguage::Toml && matches!(k, "bare_key" | "quoted_key") {
        return TokenKind::Constant;
    }

    if lang == SyntaxLanguage::Yaml && k == "plain_scalar" {
        if let Some(parent) = node.parent()
            && parent.kind() == "flow_node"
            && let Some(gp) = parent.parent()
            && gp.kind() == "block_mapping_pair"
            && gp.child(0).is_some_and(|c| c.id() == parent.id())
        {
            return TokenKind::Constant;
        }
        if matches!(text, "true" | "false" | "null" | "~") {
            return TokenKind::Keyword;
        }
        if text.parse::<f64>().is_ok() {
            return TokenKind::Number;
        }
    }

    if lang == SyntaxLanguage::Shell {
        if k == "command_name" || k == "word" {
            if let Some(parent) = node.parent()
                && parent.kind() == "command_name"
            {
                return TokenKind::Function;
            }
            if text.starts_with('-') {
                return TokenKind::Attribute;
            }
        }
        if k == "variable_name" {
            return TokenKind::Constant;
        }
    }

    if matches!(
        k,
        "identifier" | "simple_identifier" | "field_identifier" | "property_identifier"
    ) {
        // Check contextual parent for function names, types, fields, constants
        if let Some(parent) = node.parent() {
            let pk = parent.kind();
            if matches!(
                pk,
                "function_item"
                    | "function_declaration"
                    | "method_declaration"
                    | "function_definition"
                    | "call_expression"
                    | "method_invocation"
                    | "macro_invocation"
            ) {
                // Distinguish function name vs argument identifier
                let is_name_field = parent
                    .child_by_field_name("name")
                    .or_else(|| parent.child_by_field_name("function"))
                    .or_else(|| parent.child_by_field_name("macro"))
                    .is_some_and(|c| c.id() == node.id());
                if is_name_field || pk == "function_declaration" && parent.child(1).is_some_and(|c| c.id() == node.id())
                {
                    return TokenKind::Function;
                }
            }
            if matches!(
                pk,
                "class_declaration"
                    | "struct_item"
                    | "enum_item"
                    | "trait_item"
                    | "interface_declaration"
                    | "object_declaration"
                    | "user_type"
                    | "type_alias"
            ) {
                return TokenKind::Type;
            }
            if matches!(pk, "field_expression" | "navigation_suffix" | "member_expression")
                && k != "identifier"
            {
                return TokenKind::Constant;
            }
        }

        if k == "field_identifier" || k == "property_identifier" {
            return TokenKind::Constant;
        }

        // Heuristic for ALL_CAPS constants and PascalCase types (JetBrains style)
        if text.len() >= 2
            && text
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            && text.chars().any(|c| c.is_ascii_uppercase())
        {
            return TokenKind::Constant;
        }
        if text.chars().next().is_some_and(|c| c.is_ascii_uppercase())
            && text.chars().any(|c| c.is_ascii_lowercase())
        {
            return TokenKind::Type;
        }
    }

    if k == "lifetime" || k == "metavariable" {
        return TokenKind::Attribute;
    }

    TokenKind::Plain
}

/// Fast, accurate Groovy / Gradle syntax highlighter supporting Gradle DSL, comments,
/// single/double/triple strings, annotations, numbers, keywords, and types.
fn highlight_groovy(source: &str, line_offsets: &[(usize, usize)], lines: &mut FileHighlights) {
    const KEYWORDS: &[&str] = &[
        "package",
        "import",
        "class",
        "interface",
        "trait",
        "enum",
        "def",
        "val",
        "var",
        "public",
        "private",
        "protected",
        "static",
        "final",
        "abstract",
        "extends",
        "implements",
        "return",
        "if",
        "else",
        "for",
        "while",
        "switch",
        "case",
        "default",
        "try",
        "catch",
        "finally",
        "throw",
        "new",
        "true",
        "false",
        "null",
        "in",
        "as",
        "void",
        "boolean",
        "int",
        "long",
        "double",
        "float",
        "plugins",
        "android",
        "dependencies",
        "repositories",
        "buildscript",
        "allprojects",
        "subprojects",
        "defaultConfig",
        "buildTypes",
        "compileOptions",
        "kotlinOptions",
        "implementation",
        "api",
        "testImplementation",
        "androidTestImplementation",
        "kapt",
        "ksp",
        "apply",
        "task",
        "ext",
    ];

    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        // Line comment
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            let start = i;
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            push_span_across_lines(start..i, TokenKind::Comment, line_offsets, lines);
            continue;
        }
        // Block / doc comment
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            let start = i;
            let is_doc = i + 2 < len && bytes[i + 2] == b'*';
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            let kind = if is_doc {
                TokenKind::DocComment
            } else {
                TokenKind::Comment
            };
            push_span_across_lines(start..i, kind, line_offsets, lines);
            continue;
        }
        // Strings ('...' or "...")
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let quote = bytes[i];
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            push_span_across_lines(start..i, TokenKind::String, line_offsets, lines);
            continue;
        }
        // Annotation @Foo
        if bytes[i] == b'@' && i + 1 < len && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_') {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            push_span_across_lines(start..i, TokenKind::Attribute, line_offsets, lines);
            continue;
        }
        // Numbers
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'_') {
                i += 1;
            }
            push_span_across_lines(start..i, TokenKind::Number, line_offsets, lines);
            continue;
        }
        // Identifiers & keywords
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &source[start..i];
            let kind = if KEYWORDS.contains(&word) {
                TokenKind::Keyword
            } else if i < len && bytes[i] == b'(' {
                TokenKind::Function
            } else if word.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                TokenKind::Type
            } else {
                TokenKind::Plain
            };
            push_span_across_lines(start..i, kind, line_offsets, lines);
            continue;
        }

        i += 1;
    }
}

/// Lightweight highlighter for `.properties`, `.pro` (ProGuard/R8), `.ini`, `.env`, `.gitignore`.
fn highlight_properties(
    source: &str,
    line_offsets: &[(usize, usize)],
    lines: &mut FileHighlights,
) {
    for (idx, &(line_start, line_len)) in line_offsets.iter().enumerate() {
        let line = &source[line_start..(line_start + line_len)];
        let trimmed = line.trim_start();
        let lead = line.len() - trimmed.len();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('#') || trimmed.starts_with('!') || trimmed.starts_with(';') {
            lines[idx].push(HighlightSpan {
                range: lead..line_len,
                kind: TokenKind::Comment,
            });
            continue;
        }
        // ProGuard directives (`-keep`, `-dontwarn`, `-keepattributes`)
        if trimmed.starts_with('-') {
            let end_word = trimmed
                .find(char::is_whitespace)
                .unwrap_or(trimmed.len());
            lines[idx].push(HighlightSpan {
                range: lead..(lead + end_word),
                kind: TokenKind::Keyword,
            });
            continue;
        }
        // Section header `[section]`
        if trimmed.starts_with('[') && trimmed.trim_end().ends_with(']') {
            lines[idx].push(HighlightSpan {
                range: lead..line_len,
                kind: TokenKind::Tag,
            });
            continue;
        }
        // `key = value` or `key: value`
        if let Some(sep) = trimmed.find(['=', ':']) {
            let key_end = lead + sep;
            lines[idx].push(HighlightSpan {
                range: lead..key_end,
                kind: TokenKind::Constant,
            });
            lines[idx].push(HighlightSpan {
                range: key_end..(key_end + 1),
                kind: TokenKind::Operator,
            });
            let val_start = key_end + 1;
            let val = line[val_start..].trim();
            if val_start < line_len && !val.is_empty() {
                let kind = if matches!(val, "true" | "false") {
                    TokenKind::Keyword
                } else if val.parse::<f64>().is_ok() {
                    TokenKind::Number
                } else {
                    TokenKind::String
                };
                lines[idx].push(HighlightSpan {
                    range: val_start..line_len,
                    kind,
                });
            }
        }
    }
}

const TS_KEYWORDS: &[&str] = &[
    "import", "export", "from", "default", "as", "type", "interface", "enum", "class", "extends",
    "implements", "public", "private", "protected", "readonly", "abstract", "static", "async",
    "await", "function", "return", "const", "let", "var", "if", "else", "for", "while", "do",
    "switch", "case", "break", "continue", "try", "catch", "finally", "throw", "new", "typeof",
    "instanceof", "keyof", "in", "of", "true", "false", "null", "undefined", "void", "never",
    "any", "unknown", "string", "number", "boolean", "this", "super", "satisfies", "declare",
];

const SWIFT_KEYWORDS: &[&str] = &[
    "import", "class", "struct", "enum", "protocol", "extension", "actor", "func", "init",
    "deinit", "var", "let", "typealias", "associatedtype", "public", "private", "fileprivate",
    "internal", "open", "final", "static", "override", "mutating", "async", "await", "throws",
    "rethrows", "throw", "try", "catch", "if", "else", "guard", "switch", "case", "default",
    "for", "in", "while", "repeat", "return", "break", "continue", "where", "as", "is", "self",
    "Self", "super", "true", "false", "nil", "some", "any", "weak", "unowned", "lazy", "inout",
];

/// Fast, lightweight C-style tokenizer for TypeScript/TSX & Swift (replaces ~6.8MB of static tables).
fn highlight_c_style(
    source: &str,
    keywords: &[&str],
    line_offsets: &[(usize, usize)],
    lines: &mut FileHighlights,
) {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            let start = i;
            let is_doc = i + 2 < len && bytes[i + 2] == b'/';
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            push_span_across_lines(
                start..i,
                if is_doc { TokenKind::DocComment } else { TokenKind::Comment },
                line_offsets,
                lines,
            );
            continue;
        }
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            let start = i;
            let is_doc = i + 2 < len && bytes[i + 2] == b'*';
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            push_span_across_lines(
                start..i,
                if is_doc { TokenKind::DocComment } else { TokenKind::Comment },
                line_offsets,
                lines,
            );
            continue;
        }
        if matches!(bytes[i], b'"' | b'\'' | b'`') {
            let q = bytes[i];
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            push_span_across_lines(start..i, TokenKind::String, line_offsets, lines);
            continue;
        }
        if bytes[i] == b'@'
            && i + 1 < len
            && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_')
        {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            push_span_across_lines(start..i, TokenKind::Attribute, line_offsets, lines);
            continue;
        }
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'_')
            {
                i += 1;
            }
            push_span_across_lines(start..i, TokenKind::Number, line_offsets, lines);
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' || bytes[i] == b'$' {
            let start = i;
            i += 1;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
            {
                i += 1;
            }
            let word = &source[start..i];
            let kind = if keywords.contains(&word) {
                TokenKind::Keyword
            } else if i < len && bytes[i] == b'(' {
                TokenKind::Function
            } else if word.len() >= 2
                && word
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                && word.chars().any(|c| c.is_ascii_uppercase())
            {
                TokenKind::Constant
            } else if word.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                TokenKind::Type
            } else {
                TokenKind::Plain
            };
            push_span_across_lines(start..i, kind, line_offsets, lines);
            continue;
        }
        i += 1;
    }
}

/// Fast Markdown highlighter (headings, fenced code blocks, inline code, links, list markers).
fn highlight_markdown(
    source: &str,
    line_offsets: &[(usize, usize)],
    lines: &mut FileHighlights,
) {
    let mut in_fence = false;
    for (idx, &(line_start, line_len)) in line_offsets.iter().enumerate() {
        let line = &source[line_start..(line_start + line_len)];
        let trimmed = line.trim_start();
        let lead = line.len() - trimmed.len();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            lines[idx].push(HighlightSpan {
                range: lead..line_len,
                kind: TokenKind::Comment,
            });
            continue;
        }
        if in_fence {
            lines[idx].push(HighlightSpan {
                range: 0..line_len,
                kind: TokenKind::String,
            });
            continue;
        }
        if trimmed.starts_with('#') {
            lines[idx].push(HighlightSpan {
                range: lead..line_len,
                kind: TokenKind::Keyword,
            });
            continue;
        }
        if trimmed.starts_with('>') {
            lines[idx].push(HighlightSpan {
                range: lead..line_len,
                kind: TokenKind::Comment,
            });
            continue;
        }
        // Highlight inline `code` spans
        let bytes = line.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'`' {
                let s = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'`' {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
                lines[idx].push(HighlightSpan {
                    range: s..i,
                    kind: TokenKind::String,
                });
            } else {
                i += 1;
            }
        }
    }
}

/// Fast Shell / Bash / Zsh highlighter (comments, strings, variables, keywords, flags).
fn highlight_shell(
    source: &str,
    line_offsets: &[(usize, usize)],
    lines: &mut FileHighlights,
) {
    const SH_KW: &[&str] = &[
        "if", "then", "else", "elif", "fi", "for", "in", "do", "done", "while", "until", "case",
        "esac", "function", "return", "local", "export", "readonly", "set", "unset", "exit",
        "echo", "printf", "cd", "true", "false",
    ];
    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    while i < len {
        if bytes[i] == b'#' {
            let start = i;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            push_span_across_lines(start..i, TokenKind::Comment, line_offsets, lines);
            continue;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let q = bytes[i];
            let start = i;
            i += 1;
            while i < len {
                if q == b'"' && bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            push_span_across_lines(start..i, TokenKind::String, line_offsets, lines);
            continue;
        }
        if bytes[i] == b'$' {
            let start = i;
            i += 1;
            if i < len && bytes[i] == b'{' {
                while i < len && bytes[i] != b'}' && bytes[i] != b'\n' {
                    i += 1;
                }
                if i < len && bytes[i] == b'}' {
                    i += 1;
                }
            } else {
                while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
            }
            push_span_across_lines(start..i, TokenKind::Constant, line_offsets, lines);
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &source[start..i];
            if SH_KW.contains(&word) {
                push_span_across_lines(start..i, TokenKind::Keyword, line_offsets, lines);
            }
            continue;
        }
        i += 1;
    }
}

fn dedup_overlapping(spans: &mut Vec<HighlightSpan>) {
    if spans.len() <= 1 {
        return;
    }
    let mut out: Vec<HighlightSpan> = Vec::with_capacity(spans.len());
    for span in spans.drain(..) {
        if let Some(prev) = out.last()
            && span.range.start < prev.range.end
        {
            continue;
        }
        out.push(span);
    }
    *spans = out;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_highlight_major_languages() {
        let cases = [
            (
                "MainActivity.kt",
                "package com.demo\n// 注释\nclass MainActivity {\n    fun greet(name: String) = \"Hello $name\"\n}\n",
            ),
            (
                "lib.rs",
                "/// Doc\npub fn compute(x: usize) -> usize {\n    let msg = \"ok\";\n    x + 42\n}\n",
            ),
            (
                "App.java",
                "@Override\npublic class App {\n    private static final int MAX = 10;\n}\n",
            ),
            (
                "build.gradle",
                "plugins {\n    id 'com.android.application'\n}\ndependencies {\n    implementation 'androidx.core:core-ktx:1.13.1'\n}\n",
            ),
            (
                "AndroidManifest.xml",
                "<manifest package=\"com.demo\">\n    <application android:label=\"JetDiff\" />\n</manifest>\n",
            ),
            (
                "index.ts",
                "export function sum(a: number, b: number): number { return a + b; }\n",
            ),
            ("config.json", "{\"name\": \"jetdiff\", \"count\": 120}\n"),
            ("ci.yaml", "name: build\nretries: 3\n"),
            ("Cargo.toml", "[package]\nname = \"jetdiff\"\n"),
            ("README.md", "# JetDiff\nUse `jdiff` for fast review.\n"),
            ("App.swift", "struct AppView { let title = \"JetDiff\" }\n"),
            ("script.py", "def run(n: int) -> str:\n    return \"ok\"\n"),
            ("deploy.sh", "#!/usr/bin/env bash\necho \"done\"\n"),
        ];

        for (file, code) in cases {
            let hl = highlight_file(file, code);
            assert!(
                hl.iter().any(|l| !l.is_empty()),
                "Expected non-empty highlights for {file}"
            );
        }
    }

    #[test]
    fn test_xml_android_layout_highlights_tags_attrs_values_and_comments() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<!-- Main room layout -->
<LinearLayout xmlns:android="http://schemas.android.com/apk/res/android"
    android:layout_width="match_parent"
    android:layout_height="wrap_content">
    <TextView android:text="@string/app_name" />
</LinearLayout>
"#;
        let hl = highlight_file("activity_room.xml", xml);
        let kinds: Vec<TokenKind> = hl
            .iter()
            .flat_map(|line| line.iter().map(|s| s.kind))
            .collect();
        assert!(kinds.contains(&TokenKind::Comment), "XML comment must be highlighted");
        assert!(kinds.contains(&TokenKind::Tag), "XML tag must be highlighted");
        assert!(kinds.contains(&TokenKind::Constant), "XML namespace prefix must be highlighted");
        assert!(kinds.contains(&TokenKind::Type), "XML attr name must be highlighted");
        assert!(kinds.contains(&TokenKind::String), "XML attr value must be highlighted");
    }
}
