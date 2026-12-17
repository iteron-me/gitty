mod syntect_fallback;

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
    Html,
    Css,
    Properties,
    Rust,
    Go,
    C,
    Cpp,
    TypeScript,
    Tsx,
    JavaScript,
    Json,
    Yaml,
    Toml,
    Python,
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
        if file_name.ends_with(".gradle.kts") {
            return Some(Self::Kotlin);
        }
        if file_name.ends_with(".gradle") {
            return Some(Self::Groovy);
        }
        if file_name == "nginx.conf" {
            // Let TextMate's dedicated nginx grammar handle nginx.conf
            return None;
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
            "xml" | "svg" | "plist" | "xhtml" | "iml" | "xsd" | "xsl" => Some(Self::Xml),
            "html" | "htm" => Some(Self::Html),
            "css" => Some(Self::Css),
            "properties" | "pro" | "ini" | "cfg" | "conf" | "env" => Some(Self::Properties),
            "rs" => Some(Self::Rust),
            "go" => Some(Self::Go),
            "c" => Some(Self::C),
            "cpp" | "cc" | "cxx" | "c++" | "h" | "hpp" | "hh" | "hxx" | "h++" | "inl" => {
                Some(Self::Cpp)
            }
            "ts" | "mts" | "cts" => Some(Self::TypeScript),
            "tsx" => Some(Self::Tsx),
            "js" | "jsx" | "mjs" | "cjs" => Some(Self::JavaScript),
            "json" | "jsonc" => Some(Self::Json),
            "yml" | "yaml" => Some(Self::Yaml),
            "toml" => Some(Self::Toml),
            "py" | "pyi" => Some(Self::Python),
            _ => None,
        }
    }

    fn ts_language(self) -> Option<Language> {
        Some(match self {
            Self::Kotlin => tree_sitter_kotlin_ng::LANGUAGE.into(),
            Self::Java => tree_sitter_java::LANGUAGE.into(),
            Self::Xml => tree_sitter_xml::LANGUAGE_XML.into(),
            Self::Html => tree_sitter_html::LANGUAGE.into(),
            Self::Css => tree_sitter_css::LANGUAGE.into(),
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::Go => tree_sitter_go::LANGUAGE.into(),
            Self::C => tree_sitter_c::LANGUAGE.into(),
            Self::Cpp => tree_sitter_cpp::LANGUAGE.into(),
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Self::Json => tree_sitter_json::LANGUAGE.into(),
            Self::Yaml => tree_sitter_yaml::LANGUAGE.into(),
            Self::Toml => tree_sitter_toml_ng::LANGUAGE.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::Groovy | Self::Properties => return None,
        })
    }
}

/// Returns `true` when `path` uses a fast native Tree-sitter or specialized lexer
/// safe for synchronous inline re-highlighting of small files on the UI thread.
/// TextMate (`syntect`) fallback files always return `false` so they run strictly
/// on background worker threads and never block UI frames.
pub fn is_fast_inline_highlight(path: &str) -> bool {
    SyntaxLanguage::from_path(path).is_some()
}

/// Per-line highlight spans (indexed by 0-based line index).
pub type FileHighlights = Vec<Vec<HighlightSpan>>;

/// Compute syntax highlights for every line of `source`.
/// Uses native Tree-sitter for core languages (Rust, Go, C/C++, Kotlin, Java, TS/TSX/JS,
/// HTML, CSS, XML, Python, JSON, YAML, TOML), specialized lexers for Gradle/Properties,
/// and lazily-loaded TextMate (`syntect` + `two-face`, 150+ grammars) for everything else.
/// Designed to be run on background threads; never panics.
pub fn highlight_file(path: &str, source: &str) -> FileHighlights {
    let line_offsets = compute_line_offsets(source);
    let mut lines: FileHighlights = vec![Vec::new(); line_offsets.len()];

    if source.is_empty() || source.len() > 2 * 1024 * 1024 {
        return lines;
    }

    // Skip minified bundles (e.g. single-line 100KB JS/CSS/JSON) to guarantee zero stalls.
    if source.len() > 16 * 1024 && !line_offsets.is_empty() {
        let avg_line_len = source.len() / line_offsets.len();
        if avg_line_len > 4_096 {
            return lines;
        }
    }

    let Some(lang) = SyntaxLanguage::from_path(path) else {
        syntect_fallback::highlight_with_syntect(path, source, &line_offsets, &mut lines);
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
        _ => {}
    }

    highlight_tree_sitter(lang, source, 0, &line_offsets, &mut lines);

    for line_spans in &mut lines {
        line_spans.sort_by_key(|s| s.range.start);
        dedup_and_merge(line_spans);
    }

    lines
}

fn highlight_tree_sitter(
    lang: SyntaxLanguage,
    source: &str,
    base_offset: usize,
    line_offsets: &[(usize, usize)],
    lines: &mut FileHighlights,
) {
    let Some(ts_lang) = lang.ts_language() else {
        return;
    };

    let mut parser = Parser::new();
    if parser.set_language(&ts_lang).is_err() {
        return;
    }
    let Some(tree) = parser.parse(source, None) else {
        return;
    };

    let mut cursor = tree.walk();
    walk_tree(lang, source, base_offset, &mut cursor, line_offsets, lines);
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
    base_offset: usize,
    cursor: &mut tree_sitter::TreeCursor<'_>,
    line_offsets: &[(usize, usize)],
    lines: &mut FileHighlights,
) {
    let mut reached_root = false;
    while !reached_root {
        let node = cursor.node();
        let whole_token = classify_whole_node(lang, node, source);

        if let Some(kind) = whole_token {
            push_span_across_lines(
                (base_offset + node.start_byte())..(base_offset + node.end_byte()),
                kind,
                line_offsets,
                lines,
            );
        } else if lang == SyntaxLanguage::Html
            && node.kind() == "raw_text"
            && let Some(parent) = node.parent()
            && matches!(parent.kind(), "script_element" | "style_element")
        {
            // Recursively highlight embedded `<script>` and `<style>` blocks inside HTML
            let sub_lang = if parent.kind() == "script_element" {
                SyntaxLanguage::JavaScript
            } else {
                SyntaxLanguage::Css
            };
            let start = node.start_byte();
            let end = node.end_byte();
            if end > start && end <= source.len() {
                highlight_tree_sitter(
                    sub_lang,
                    &source[start..end],
                    base_offset + start,
                    line_offsets,
                    lines,
                );
            }
        } else if lang == SyntaxLanguage::Xml
            && node.kind() == "Name"
            && node
                .parent()
                .is_some_and(|p| matches!(p.kind(), "Attribute" | "PseudoAtt"))
        {
            // Android Studio XML style: split `android:layout_width` into namespace prefix + attr name
            let text = node.utf8_text(source.as_bytes()).unwrap_or("");
            let start = base_offset + node.start_byte();
            let end = base_offset + node.end_byte();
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
            push_span_across_lines(
                (base_offset + node.start_byte())..(base_offset + node.end_byte()),
                kind,
                line_offsets,
                lines,
            );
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

/// Some compound nodes (strings, comments, annotations, CSS color/numeric values)
/// should be colored as a single unit.
fn classify_whole_node(lang: SyntaxLanguage, node: Node<'_>, source: &str) -> Option<TokenKind> {
    if !node.is_named() {
        return None;
    }
    let k = node.kind();
    if k.eq_ignore_ascii_case("comment") || k.to_ascii_lowercase().contains("comment") {
        let text = node.utf8_text(source.as_bytes()).unwrap_or("");
        if text.starts_with("/**") || text.starts_with("///") || text.starts_with("//!") {
            return Some(TokenKind::DocComment);
        }
        return Some(TokenKind::Comment);
    }

    // Template strings with `${...}` interpolations should descend so inner expressions highlight
    if k == "template_string" {
        let mut has_sub = false;
        let mut c = node.walk();
        for child in node.children(&mut c) {
            if child.kind() == "template_substitution" {
                has_sub = true;
                break;
            }
        }
        if !has_sub {
            return Some(TokenKind::String);
        }
        return None;
    }

    if matches!(
        k,
        "string_literal"
            | "raw_string_literal"
            | "char_literal"
            | "rune_literal"
            | "interpreted_string_literal"
            | "line_string_literal"
            | "multi_line_string_literal"
            | "multiline_string_literal"
            | "character_literal"
            | "system_lib_string"
            | "string"
            | "regex"
            | "string_value"
            | "single_quote_scalar"
            | "double_quote_scalar"
            | "raw_string"
            | "att_value"
            | "AttValue"
            | "PseudoAttValue"
            | "EntityValue"
            | "SystemLiteral"
            | "PubidLiteral"
            | "EncName"
            | "quoted_attribute_value"
    ) {
        // For JSON/YAML/TOML, color object keys as Constant instead of plain strings.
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

    if lang == SyntaxLanguage::Html {
        if k == "doctype" {
            return Some(TokenKind::Tag);
        }
        if k == "entity" {
            return Some(TokenKind::Constant);
        }
        if k == "attribute_value" {
            return Some(TokenKind::String);
        }
    }

    if lang == SyntaxLanguage::Css {
        if matches!(k, "color_value" | "integer_value" | "float_value") {
            return Some(TokenKind::Number);
        }
        if matches!(k, "class_selector" | "id_selector") {
            return Some(TokenKind::Function);
        }
        if k == "important" {
            return Some(TokenKind::Attribute);
        }
    }

    if matches!(
        k,
        "attribute_item"
            | "inner_attribute_item"
            | "annotation"
            | "marker_annotation"
            | "decorator"
            | "attribute_declaration"
            | "attribute_specifier"
            | "attribute"
    ) && !matches!(lang, SyntaxLanguage::Xml | SyntaxLanguage::Html)
    {
        return Some(TokenKind::Attribute);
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
        if lang == SyntaxLanguage::Html {
            if matches!(text, "<" | ">" | "</" | "/>" | "<!") {
                return TokenKind::Tag;
            }
            if text == "=" {
                return TokenKind::Operator;
            }
            return TokenKind::Plain;
        }
        if matches!(
            lang,
            SyntaxLanguage::TypeScript | SyntaxLanguage::Tsx | SyntaxLanguage::JavaScript
        ) {
            if node
                .parent()
                .is_some_and(|p| p.kind() == "predefined_type")
            {
                return TokenKind::Type;
            }
            if matches!(text, "`") {
                return TokenKind::String;
            }
            if matches!(text, "${") {
                return TokenKind::Keyword;
            }
            if matches!(text, "<" | ">" | "</" | "/>")
                && node.parent().is_some_and(|p| {
                    matches!(
                        p.kind(),
                        "jsx_opening_element" | "jsx_closing_element" | "jsx_self_closing_element"
                    )
                })
            {
                return TokenKind::Tag;
            }
        }
        if matches!(lang, SyntaxLanguage::C | SyntaxLanguage::Cpp) && text.starts_with('#') {
            return TokenKind::Attribute;
        }
        if lang == SyntaxLanguage::Css && text.starts_with('@') {
            return TokenKind::Attribute;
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

    // Handle YAML scalars BEFORE generic `k.contains("string")` so YAML keys aren't colored as strings
    if lang == SyntaxLanguage::Yaml {
        let is_yaml_key = {
            let mut cur = Some(node);
            let mut found = false;
            for _ in 0..4 {
                let Some(n) = cur else { break };
                if let Some(p) = n.parent()
                    && p.kind() == "block_mapping_pair"
                    && p.child(0).is_some_and(|c| c.id() == n.id())
                {
                    found = true;
                    break;
                }
                cur = n.parent();
            }
            found
        };
        if is_yaml_key {
            return TokenKind::Constant;
        }
        if matches!(k, "boolean_scalar" | "null_scalar")
            || matches!(text, "true" | "false" | "null" | "~")
        {
            return TokenKind::Keyword;
        }
        if matches!(k, "integer_scalar" | "float_scalar") || text.parse::<f64>().is_ok() {
            return TokenKind::Number;
        }
        if matches!(k, "string_scalar" | "plain_scalar") {
            return TokenKind::String;
        }
    }

    if k.contains("string") || k.contains("char_literal") || k == "escape_sequence" {
        if k == "escape_sequence" {
            return TokenKind::Keyword;
        }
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
                | "int_literal"
                | "imaginary_literal"
                | "unit"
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
            | "nullptr"
            | "undefined"
            | "none"
            | "nil"
            | "iota"
            | "self"
            | "super"
            | "this"
            | "crate"
            | "auto"
            | "mutable_specifier"
            | "visibility_modifier"
            | "storage_class"
            | "storage_class_specifier"
            | "type_qualifier"
            | "virtual"
            | "accessibility_modifier"
            | "override_modifier"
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
            | "sized_type_specifier"
            | "placeholder_type_specifier"
            | "namespace_identifier"
            | "package_identifier"
    ) {
        return TokenKind::Type;
    }

    if matches!(lang, SyntaxLanguage::C | SyntaxLanguage::Cpp) && k == "preproc_directive" {
        return TokenKind::Attribute;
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

    if lang == SyntaxLanguage::Html {
        if matches!(k, "tag_name" | "erroneous_end_tag_name") {
            return TokenKind::Tag;
        }
        if k == "attribute_name" {
            return TokenKind::Type;
        }
        if k == "attribute_value" {
            return TokenKind::String;
        }
        if k == "entity" {
            return TokenKind::Constant;
        }
    }

    if lang == SyntaxLanguage::Css {
        if k == "at_keyword" {
            return TokenKind::Attribute;
        }
        if k == "property_name" {
            return TokenKind::Constant;
        }
        if k == "tag_name" {
            return TokenKind::Tag;
        }
        if matches!(k, "function_name" | "class_name" | "id_name") {
            return TokenKind::Function;
        }
        if k == "plain_value" {
            return TokenKind::Keyword;
        }
        if k == "feature_name" {
            return TokenKind::Type;
        }
    }

    if lang == SyntaxLanguage::Toml && matches!(k, "bare_key" | "quoted_key") {
        return TokenKind::Constant;
    }

    if matches!(
        k,
        "identifier"
            | "simple_identifier"
            | "field_identifier"
            | "property_identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern"
            | "statement_identifier"
    ) {
        if let Some(parent) = node.parent() {
            let pk = parent.kind();

            // JSX tag names & attributes (TSX / JSX)
            if matches!(
                pk,
                "jsx_opening_element" | "jsx_closing_element" | "jsx_self_closing_element"
            ) && parent
                .child_by_field_name("name")
                .is_some_and(|c| c.id() == node.id())
            {
                if text.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                    return TokenKind::Type;
                }
                return TokenKind::Tag;
            }
            if pk == "jsx_attribute" {
                return TokenKind::Type;
            }

            // C/C++ macro definitions `#define FOO`
            if matches!(pk, "preproc_def" | "preproc_function_def")
                && parent
                    .child_by_field_name("name")
                    .is_some_and(|c| c.id() == node.id())
            {
                return TokenKind::Attribute;
            }

            // Function / method definitions & invocations
            if matches!(
                pk,
                "function_item"
                    | "function_declaration"
                    | "method_declaration"
                    | "method_definition"
                    | "function_definition"
                    | "function_declarator"
                    | "function_signature"
                    | "call_expression"
                    | "method_invocation"
                    | "macro_invocation"
            ) {
                let is_name_field = parent
                    .child_by_field_name("name")
                    .or_else(|| parent.child_by_field_name("function"))
                    .or_else(|| parent.child_by_field_name("declarator"))
                    .or_else(|| parent.child_by_field_name("macro"))
                    .is_some_and(|c| c.id() == node.id());
                if is_name_field
                    || pk == "function_declaration"
                        && parent.child(1).is_some_and(|c| c.id() == node.id())
                {
                    return TokenKind::Function;
                }
            }

            // Method call via `obj.method(...)` in Go / JS / TS / C++ / Rust
            if matches!(
                pk,
                "selector_expression" | "member_expression" | "field_expression"
            ) && parent
                .parent()
                .is_some_and(|gp| gp.kind() == "call_expression")
                && parent
                    .child_by_field_name("field")
                    .or_else(|| parent.child_by_field_name("property"))
                    .is_some_and(|c| c.id() == node.id())
            {
                return TokenKind::Function;
            }

            if matches!(
                pk,
                "class_declaration"
                    | "struct_item"
                    | "struct_specifier"
                    | "class_specifier"
                    | "enum_item"
                    | "enum_specifier"
                    | "trait_item"
                    | "interface_declaration"
                    | "object_declaration"
                    | "user_type"
                    | "type_alias"
                    | "type_alias_declaration"
                    | "type_spec"
            ) {
                return TokenKind::Type;
            }

            if matches!(
                pk,
                "field_expression" | "navigation_suffix" | "member_expression" | "selector_expression"
            ) && k != "identifier"
            {
                return TokenKind::Constant;
            }
        }

        if matches!(
            k,
            "field_identifier"
                | "property_identifier"
                | "shorthand_property_identifier"
                | "shorthand_property_identifier_pattern"
        ) {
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
        // Numbers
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

fn dedup_and_merge(spans: &mut Vec<HighlightSpan>) {
    if spans.len() <= 1 {
        return;
    }
    let mut out: Vec<HighlightSpan> = Vec::with_capacity(spans.len());
    for span in spans.drain(..) {
        if let Some(prev) = out.last_mut() {
            if span.range.start < prev.range.end {
                continue;
            }
            if prev.kind == span.kind && prev.range.end == span.range.start {
                prev.range.end = span.range.end;
                continue;
            }
        }
        out.push(span);
    }
    *spans = out;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn test_highlight_major_languages() {
        let cases = [
            // Tree-sitter core languages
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
                "server.go",
                "package main\nimport \"fmt\"\n// Handler comment\ntype Server struct { Port int }\nfunc (s *Server) Start() { fmt.Println(\"ok\", s.Port) }\n",
            ),
            (
                "main.c",
                "#include <stdio.h>\n#define MAX_LEN 64\nint add(int a, int b) {\n    /* sum */\n    return a + b;\n}\n",
            ),
            (
                "engine.cpp",
                "#include <vector>\nnamespace app {\nclass Engine {\npublic:\n    int run(const std::vector<int>& xs) { return 42; }\n};\n}\n",
            ),
            (
                "index.ts",
                "export interface User { id: number; name: string; }\nexport function sum(a: number, b: number): number { return a + b; }\n",
            ),
            (
                "Button.tsx",
                "export function Button({ label }: { label: string }) {\n    return <div className=\"btn\"><Icon />{label}</div>;\n}\n",
            ),
            (
                "index.html",
                "<!DOCTYPE html>\n<html><head><style>.btn { color: #ff0000; }</style></head><body><div id=\"app\">Hello</div><script>const x = 1;</script></body></html>\n",
            ),
            (
                "styles.css",
                "/* theme */\n@media (min-width: 768px) {\n  .card { display: flex; color: #548af7; padding: 12px; }\n}\n",
            ),
            (
                "build.gradle",
                "plugins {\n    id 'com.android.application'\n}\ndependencies {\n    implementation 'androidx.core:core-ktx:1.13.1'\n}\n",
            ),
            (
                "AndroidManifest.xml",
                "<manifest package=\"com.demo\">\n    <application android:label=\"JetDiff\" />\n</manifest>\n",
            ),
            ("config.json", "{\"name\": \"jetdiff\", \"count\": 120}\n"),
            ("ci.yaml", "name: build\nretries: 3\n"),
            ("Cargo.toml", "[package]\nname = \"jetdiff\"\n"),
            ("script.py", "def run(n: int) -> str:\n    return \"ok\"\n"),
            // Syntect + two-face fallback languages (frontend, backend, mobile, DevOps)
            (
                "App.vue",
                "<template><div class=\"box\">{{ msg }}</div></template>\n<script setup lang=\"ts\">\nconst msg: string = \"hi\";\n</script>\n<style scoped>.box { color: red; }</style>\n",
            ),
            (
                "theme.scss",
                "$primary: #4c8dff;\n.panel { background: $primary; &:hover { opacity: 0.9; } }\n",
            ),
            (
                "query.sql",
                "-- Fetch active users\nSELECT id, name FROM users WHERE active = TRUE LIMIT 20;\n",
            ),
            (
                "Dockerfile",
                "FROM rust:1.85-alpine AS builder\nWORKDIR /app\nCOPY . .\nRUN cargo build --release\n",
            ),
            (
                "service.proto",
                "syntax = \"proto3\";\nmessage User { int64 id = 1; string name = 2; }\n",
            ),
            (
                "Program.cs",
                "using System;\npublic class Program { public static void Main() { Console.WriteLine(\"hi\"); } }\n",
            ),
            (
                "index.php",
                "<?php\nfunction greet(string $name): string { return \"Hello $name\"; }\n",
            ),
            (
                "app.rb",
                "class Greeter\n  def hello(name)\n    puts \"Hi #{name}\"\n  end\nend\n",
            ),
            (
                "main.dart",
                "class App { final String title = 'Gitty'; int run() => 1; }\n",
            ),
            ("App.swift", "struct AppView { let title = \"JetDiff\" }\n"),
            ("README.md", "# JetDiff\nUse `jdiff` for fast review.\n"),
            ("deploy.sh", "#!/usr/bin/env bash\necho \"done\"\n"),
            (
                "CMakeLists.txt",
                "cmake_minimum_required(VERSION 3.20)\nproject(demo CXX)\nadd_executable(demo main.cpp)\n",
            ),
            (
                "ViewController.m",
                "#import <Foundation/Foundation.h>\n@interface App : NSObject\n@end\n",
            ),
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
    fn test_cpp_go_tsx_html_css_semantic_tokens() {
        let cpp = "#include <vector>\nint main() { return 0; }\n";
        let cpp_kinds: Vec<TokenKind> = highlight_file("main.cpp", cpp)
            .into_iter()
            .flatten()
            .map(|s| s.kind)
            .collect();
        assert!(cpp_kinds.contains(&TokenKind::Attribute), "C++ #include should be Attribute");
        assert!(cpp_kinds.contains(&TokenKind::String), "C++ <vector> should be String");
        assert!(cpp_kinds.contains(&TokenKind::Function), "C++ main should be Function");

        let go = "package main\ntype Config struct { Host string }\nfunc run() { _ = 1 }\n";
        let go_kinds: Vec<TokenKind> = highlight_file("main.go", go)
            .into_iter()
            .flatten()
            .map(|s| s.kind)
            .collect();
        assert!(go_kinds.contains(&TokenKind::Keyword));
        assert!(go_kinds.contains(&TokenKind::Type));
        assert!(go_kinds.contains(&TokenKind::Function));
        assert!(go_kinds.contains(&TokenKind::Number));

        let tsx = "const el = <Card title=\"hi\"><span>{count}</span></Card>;\n";
        let tsx_kinds: Vec<TokenKind> = highlight_file("App.tsx", tsx)
            .into_iter()
            .flatten()
            .map(|s| s.kind)
            .collect();
        assert!(tsx_kinds.contains(&TokenKind::Tag));
        assert!(tsx_kinds.contains(&TokenKind::Type));
        assert!(tsx_kinds.contains(&TokenKind::String));

        let html = "<div><script>function f() { return 1; }</script><style>.a { color: #fff; }</style></div>\n";
        let html_kinds: Vec<TokenKind> = highlight_file("page.html", html)
            .into_iter()
            .flatten()
            .map(|s| s.kind)
            .collect();
        assert!(html_kinds.contains(&TokenKind::Tag));
        assert!(html_kinds.contains(&TokenKind::Function));
        assert!(html_kinds.contains(&TokenKind::Number));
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

    #[test]
    fn test_minified_and_large_files_never_stall() {
        // 100KB single-line minified JS & SQL must finish almost instantaneously
        let minified_js = format!("const x={};", "1+".repeat(50_000));
        let t0 = Instant::now();
        let hl = highlight_file("bundle.min.js", &minified_js);
        assert_eq!(hl.len(), 1);
        assert!(
            t0.elapsed().as_millis() < 50,
            "Minified JS took too long: {:?}",
            t0.elapsed()
        );

        let minified_sql = format!("SELECT {};", "'a',".repeat(25_000));
        let t1 = Instant::now();
        let hl_sql = highlight_file("dump.sql", &minified_sql);
        assert_eq!(hl_sql.len(), 1);
        assert!(
            t1.elapsed().as_millis() < 50,
            "Minified SQL took too long: {:?}",
            t1.elapsed()
        );
    }

    #[test]
    fn test_fast_inline_classification() {
        assert!(is_fast_inline_highlight("main.cpp"));
        assert!(is_fast_inline_highlight("server.go"));
        assert!(is_fast_inline_highlight("App.tsx"));
        assert!(is_fast_inline_highlight("styles.css"));
        assert!(is_fast_inline_highlight("index.html"));
        assert!(!is_fast_inline_highlight("App.vue"));
        assert!(!is_fast_inline_highlight("query.sql"));
        assert!(!is_fast_inline_highlight("Dockerfile"));
    }

    #[test]
    fn test_syntect_fallback_semantic_tokens_and_perf() {
        // Warm up lazy SyntaxSet once
        let t_warm = Instant::now();
        let sql_hl = highlight_file(
            "query.sql",
            "-- Active users\nSELECT id, name FROM users WHERE active = TRUE LIMIT 20;\n",
        );
        let warm_ms = t_warm.elapsed().as_millis();
        let sql_kinds: Vec<TokenKind> = sql_hl.into_iter().flatten().map(|s| s.kind).collect();
        assert!(sql_kinds.contains(&TokenKind::Comment));
        assert!(sql_kinds.contains(&TokenKind::Keyword));
        assert!(sql_kinds.contains(&TokenKind::Number));

        let vue_hl = highlight_file(
            "App.vue",
            "<template><div class=\"card\">{{ title }}</div></template>\n<script setup lang=\"ts\">\nconst title: string = \"hello\";\n</script>\n<style scoped>.card { color: #4c8dff; }</style>\n",
        );
        let vue_kinds: Vec<TokenKind> = vue_hl.into_iter().flatten().map(|s| s.kind).collect();
        assert!(vue_kinds.contains(&TokenKind::Tag));
        assert!(vue_kinds.contains(&TokenKind::String));
        assert!(vue_kinds.contains(&TokenKind::Keyword));

        let docker_hl = highlight_file(
            "Dockerfile",
            "# Build stage\nFROM rust:1.85-alpine AS builder\nRUN cargo build --release\n",
        );
        let docker_kinds: Vec<TokenKind> =
            docker_hl.into_iter().flatten().map(|s| s.kind).collect();
        assert!(docker_kinds.contains(&TokenKind::Comment));
        assert!(docker_kinds.contains(&TokenKind::Keyword));

        // Throughput check: 2,000-line C++ & Go (Tree-sitter) + 1,000-line SQL (Syntect)
        let big_cpp: String = (0..500)
            .map(|i| {
                format!(
                    "// item {i}\nint compute_{i}(int x) {{\n    return x * {i} + 1;\n}}\n"
                )
            })
            .collect();
        let t_cpp = Instant::now();
        let cpp_res = highlight_file("big.cpp", &big_cpp);
        let cpp_ms = t_cpp.elapsed().as_millis();
        assert_eq!(cpp_res.len(), 2000);

        let big_go: String = (0..500)
            .map(|i| {
                format!(
                    "// handler {i}\nfunc handle{i}(x int) int {{\n\treturn x + {i}\n}}\n"
                )
            })
            .collect();
        let t_go = Instant::now();
        let go_res = highlight_file("big.go", &big_go);
        let go_ms = t_go.elapsed().as_millis();
        assert_eq!(go_res.len(), 2000);

        let big_sql: String = (0..500)
            .map(|i| format!("-- query {i}\nSELECT id, name FROM t_{i} WHERE score > {i};\n"))
            .collect();
        let t_sql = Instant::now();
        let sql_res = highlight_file("big.sql", &big_sql);
        let sql_ms = t_sql.elapsed().as_millis();
        assert_eq!(sql_res.len(), 1000);

        eprintln!(
            "[syntax-bench] syntect_first_load={warm_ms}ms, cpp_2k={cpp_ms}ms, go_2k={go_ms}ms, sql_1k={sql_ms}ms"
        );
        // Hard upper bounds even in debug builds
        assert!(sql_ms < 400, "1,000-line SQL took too long: {sql_ms}ms");
    }
}
