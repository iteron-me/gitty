use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};

use crate::{FileHighlights, HighlightSpan, TokenKind};

/// Max file size for regex-based TextMate highlighting (512 KB).
/// Larger files are skipped so background workers never spend excessive CPU on dumps.
const MAX_SYNTECT_BYTES: usize = 512 * 1024;

/// Max line count for regex-based TextMate highlighting.
const MAX_SYNTECT_LINES: usize = 15_000;

/// Skip regex tokenization on minified/ultra-long lines (> 2 KB) to prevent backtracking stalls.
const MAX_SYNTECT_LINE_BYTES: usize = 2_048;

/// Hard wall-clock budget per file for regex-based highlighting so workers stay responsive.
const SYNTECT_TIME_BUDGET: Duration = Duration::from_millis(180);

static SYNTAX_SET: OnceLock<SyntaxSet> = OnceLock::new();
static MATCHERS: OnceLock<ScopeMatchers> = OnceLock::new();

fn syntax_set() -> &'static SyntaxSet {
    SYNTAX_SET.get_or_init(two_face::syntax::extra_newlines)
}

/// Pre-parsed TextMate scope prefixes for zero-allocation `Scope::is_prefix_of` classification.
struct ScopeMatchers {
    source_root: Scope,
    doc_comment_block: Scope,
    doc_comment_line: Scope,
    comment: Scope,
    escape: Scope,
    string_interpolated: Scope,
    string_embedded: Scope,
    string_unquoted_meta: Scope,
    string: Scope,
    number: Scope,
    const_lang: Scope,
    const_bool: Scope,
    const_other: Scope,
    support_const: Scope,
    var_const: Scope,
    var_enum_member: Scope,
    var_param: Scope,
    var_type: Scope,
    var_stage: Scope,
    var_other: Scope,
    tag_name: Scope,
    tag_punct: Scope,
    attr_name: Scope,
    annotation_meta: Scope,
    annotation_storage: Scope,
    attr_modifier: Scope,
    decorator_meta: Scope,
    preprocessor_meta: Scope,
    directive_kw: Scope,
    macro_name: Scope,
    fn_name: Scope,
    fn_support: Scope,
    fn_var: Scope,
    field_name: Scope,
    context_name: Scope,
    type_name: Scope,
    class_name: Scope,
    struct_name: Scope,
    enum_name: Scope,
    interface_name: Scope,
    trait_name: Scope,
    inherited_class: Scope,
    support_type: Scope,
    support_class: Scope,
    primitive_type: Scope,
    sql_storage_type: Scope,
    property_support: Scope,
    property_meta: Scope,
    label_name: Scope,
    var_member: Scope,
    var_property: Scope,
    var_obj_property: Scope,
    var_other_readwrite_member: Scope,
    heading_markup: Scope,
    section_name: Scope,
    raw_inline_markup: Scope,
    raw_markup: Scope,
    bold_markup: Scope,
    italic_markup: Scope,
    link_markup: Scope,
    quote_markup: Scope,
    operator_logical_kw: Scope,
    operator_dockerfile_kw: Scope,
    operator_kw: Scope,
    keyword: Scope,
    storage_type: Scope,
    storage_modifier: Scope,
    var_lang: Scope,
    punctuation: Scope,
}

fn scope(s: &str) -> Scope {
    Scope::new(s).expect("valid static TextMate scope")
}

fn matchers() -> &'static ScopeMatchers {
    MATCHERS.get_or_init(|| ScopeMatchers {
        source_root: scope("source"),
        doc_comment_block: scope("comment.block.documentation"),
        doc_comment_line: scope("comment.line.documentation"),
        comment: scope("comment"),
        escape: scope("constant.character.escape"),
        string_interpolated: scope("meta.interpolation"),
        string_embedded: scope("meta.embedded"),
        string_unquoted_meta: scope("meta.string.unquoted"),
        string: scope("string"),
        number: scope("constant.numeric"),
        const_lang: scope("constant.language"),
        const_bool: scope("constant.boolean"),
        const_other: scope("constant.other"),
        support_const: scope("support.constant"),
        var_const: scope("variable.other.constant"),
        var_enum_member: scope("variable.other.enummember"),
        var_param: scope("variable.parameter"),
        var_type: scope("variable.type"),
        var_stage: scope("variable.stage-name"),
        var_other: scope("variable.other"),
        tag_name: scope("entity.name.tag"),
        tag_punct: scope("punctuation.definition.tag"),
        attr_name: scope("entity.other.attribute-name"),
        annotation_meta: scope("meta.annotation"),
        annotation_storage: scope("storage.type.annotation"),
        attr_modifier: scope("storage.modifier.attribute"),
        decorator_meta: scope("meta.decorator"),
        preprocessor_meta: scope("meta.preprocessor"),
        directive_kw: scope("keyword.control.directive"),
        macro_name: scope("entity.name.macro"),
        fn_name: scope("entity.name.function"),
        fn_support: scope("support.function"),
        fn_var: scope("variable.function"),
        field_name: scope("entity.name.field"),
        context_name: scope("entity.name.context"),
        type_name: scope("entity.name.type"),
        class_name: scope("entity.name.class"),
        struct_name: scope("entity.name.struct"),
        enum_name: scope("entity.name.enum"),
        interface_name: scope("entity.name.interface"),
        trait_name: scope("entity.name.trait"),
        inherited_class: scope("entity.other.inherited-class"),
        support_type: scope("support.type"),
        support_class: scope("support.class"),
        primitive_type: scope("storage.type.primitive"),
        sql_storage_type: scope("storage.type.sql"),
        property_support: scope("support.type.property-name"),
        property_meta: scope("meta.property-name"),
        label_name: scope("entity.name.label"),
        var_member: scope("variable.other.member"),
        var_property: scope("variable.other.property"),
        var_obj_property: scope("variable.other.object.property"),
        var_other_readwrite_member: scope("variable.other.readwrite.member"),
        heading_markup: scope("markup.heading"),
        section_name: scope("entity.name.section"),
        raw_inline_markup: scope("markup.raw.inline"),
        raw_markup: scope("markup.raw"),
        bold_markup: scope("markup.bold"),
        italic_markup: scope("markup.italic"),
        link_markup: scope("markup.underline.link"),
        quote_markup: scope("markup.quote"),
        operator_logical_kw: scope("keyword.operator.logical"),
        operator_dockerfile_kw: scope("keyword.operator.dockerfile"),
        operator_kw: scope("keyword.operator"),
        keyword: scope("keyword"),
        storage_type: scope("storage.type"),
        storage_modifier: scope("storage.modifier"),
        var_lang: scope("variable.language"),
        punctuation: scope("punctuation"),
    })
}

fn find_syntax<'a>(
    ss: &'a SyntaxSet,
    path: &str,
    first_line: &str,
) -> Option<&'a SyntaxReference> {
    let p = Path::new(path);
    let file_name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let file_lower = file_name.to_ascii_lowercase();
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
    let ext_lower = ext.to_ascii_lowercase();

    let candidate = if file_lower == "dockerfile"
        || file_lower.starts_with("dockerfile.")
        || ext_lower == "dockerfile"
    {
        ss.find_syntax_by_name("Dockerfile")
            .or_else(|| ss.find_syntax_by_extension("Dockerfile"))
    } else if file_lower == "cmakelists.txt" || ext_lower == "cmake" {
        ss.find_syntax_by_name("CMake")
            .or_else(|| ss.find_syntax_by_extension("cmake"))
    } else if file_lower == "makefile" || file_lower == "gnumakefile" || ext_lower == "mk" {
        ss.find_syntax_by_name("Makefile")
            .or_else(|| ss.find_syntax_by_extension("Makefile"))
    } else if file_lower == "go.mod" {
        ss.find_syntax_by_name("Go Module")
            .or_else(|| ss.find_syntax_by_name("Go"))
    } else if ext_lower == "m" {
        ss.find_syntax_by_name("Objective-C")
            .or_else(|| ss.find_syntax_by_extension("m"))
    } else if ext_lower == "mm" {
        ss.find_syntax_by_name("Objective-C++")
            .or_else(|| ss.find_syntax_by_extension("mm"))
    } else if matches!(ext_lower.as_str(), "sh" | "bash" | "zsh")
        || file_lower.ends_with(".bashrc")
        || file_lower.ends_with(".zshrc")
        || file_lower == ".bashrc"
        || file_lower == ".zshrc"
        || file_lower == ".profile"
    {
        ss.find_syntax_by_name("Bourne Again Shell (bash)")
            .or_else(|| ss.find_syntax_by_extension("sh"))
    } else if matches!(ext_lower.as_str(), "md" | "markdown" | "mdx") {
        ss.find_syntax_by_name("Markdown")
            .or_else(|| ss.find_syntax_by_extension("md"))
    } else if ext_lower == "vue" {
        ss.find_syntax_by_extension("vue")
            .or_else(|| ss.find_syntax_by_name("Vue Component"))
            .or_else(|| ss.find_syntax_by_name("HTML"))
    } else if ext_lower == "svelte" {
        ss.find_syntax_by_extension("svelte")
            .or_else(|| ss.find_syntax_by_name("Svelte"))
            .or_else(|| ss.find_syntax_by_name("HTML"))
    } else if ext_lower == "proto" {
        ss.find_syntax_by_extension("proto")
            .or_else(|| ss.find_syntax_by_name("Protocol Buffer"))
    } else if matches!(ext_lower.as_str(), "graphql" | "gql") {
        ss.find_syntax_by_extension("graphql")
            .or_else(|| ss.find_syntax_by_name("GraphQL"))
    } else if ext_lower == "nginx" || file_lower == "nginx.conf" {
        ss.find_syntax_by_name("nginx")
            .or_else(|| ss.find_syntax_by_extension("nginx"))
    } else {
        None
    };

    let syntax = candidate
        .or_else(|| {
            if !file_name.is_empty() {
                ss.find_syntax_by_extension(file_name)
            } else {
                None
            }
        })
        .or_else(|| {
            if !ext.is_empty() {
                ss.find_syntax_by_extension(ext)
                    .or_else(|| ss.find_syntax_by_extension(&ext_lower))
            } else {
                None
            }
        })
        .or_else(|| {
            if first_line.starts_with("#!") {
                ss.find_syntax_by_first_line(first_line)
            } else {
                None
            }
        })?;

    if syntax.name.eq_ignore_ascii_case("Plain Text") {
        return None;
    }
    Some(syntax)
}

/// Map a TextMate `ScopeStack` onto Gitty's unified JetBrains Dark/Light `TokenKind`.
fn classify_scope_stack(stack: &ScopeStack, m: &ScopeMatchers) -> TokenKind {
    let scopes = stack.as_slice();
    if scopes.is_empty() {
        return TokenKind::Plain;
    }

    let last_idx = scopes.len() - 1;
    let leaf_is_punctuation = m.punctuation.is_prefix_of(scopes[last_idx]);

    // Walk innermost -> outermost so embedded expressions (e.g. `${x}` in strings,
    // `<script>` in Vue, or fenced `source.c++` in Markdown) take precedence.
    let mut is_in_string = false;
    let mut is_in_preprocessor = false;
    let mut is_in_annotation = false;
    let mut passed_embedded_source = false;

    for (idx, &sc) in scopes.iter().enumerate().rev() {
        // Comments always win immediately
        if m.doc_comment_block.is_prefix_of(sc) || m.doc_comment_line.is_prefix_of(sc) {
            return TokenKind::DocComment;
        }
        if m.comment.is_prefix_of(sc) {
            return TokenKind::Comment;
        }

        // Escape sequences inside strings (e.g. `\n`, `\u001b`)
        if m.escape.is_prefix_of(sc) {
            return TokenKind::Keyword;
        }

        // Stop inspecting outer string/template scope once we hit an embedded interpolation boundary
        if m.string_interpolated.is_prefix_of(sc) || m.string_embedded.is_prefix_of(sc) {
            break;
        }

        // Tag brackets & names in HTML/Vue/Svelte/XML
        if m.tag_name.is_prefix_of(sc) || m.tag_punct.is_prefix_of(sc) {
            return TokenKind::Tag;
        }
        if m.attr_name.is_prefix_of(sc) {
            return TokenKind::Type;
        }

        // Track when we cross an embedded `source.*` scope (e.g. fenced code block inside Markdown)
        // so outer `markup.raw.code-fence` doesn't tint plain identifiers green.
        if idx > 0 && m.source_root.is_prefix_of(sc) {
            passed_embedded_source = true;
            continue;
        }

        // Strings
        if m.string.is_prefix_of(sc) || m.string_unquoted_meta.is_prefix_of(sc) {
            is_in_string = true;
            continue;
        }

        // Markup (Markdown headings, inline code, links, quotes, bold/italic)
        if m.heading_markup.is_prefix_of(sc) || m.section_name.is_prefix_of(sc) {
            return TokenKind::Keyword;
        }
        if m.raw_inline_markup.is_prefix_of(sc)
            || (!passed_embedded_source && m.raw_markup.is_prefix_of(sc))
        {
            return TokenKind::String;
        }
        if m.link_markup.is_prefix_of(sc) {
            return TokenKind::Function;
        }
        if m.quote_markup.is_prefix_of(sc) {
            return TokenKind::Comment;
        }
        if m.bold_markup.is_prefix_of(sc) {
            return TokenKind::Type;
        }
        if m.italic_markup.is_prefix_of(sc) {
            return TokenKind::Attribute;
        }

        // If the innermost leaf is punctuation, only let string/comment/tag/annotation/operator color it
        if leaf_is_punctuation {
            if m.operator_kw.is_prefix_of(sc) {
                return TokenKind::Operator;
            }
            if m.attr_modifier.is_prefix_of(sc) || m.annotation_storage.is_prefix_of(sc) {
                return TokenKind::Attribute;
            }
            continue;
        }

        // Numbers
        if m.number.is_prefix_of(sc) {
            return TokenKind::Number;
        }

        // Annotations / decorators / macros / preprocessor directives / parameters
        if m.annotation_storage.is_prefix_of(sc)
            || m.attr_modifier.is_prefix_of(sc)
            || m.directive_kw.is_prefix_of(sc)
            || m.macro_name.is_prefix_of(sc)
            || m.var_param.is_prefix_of(sc)
        {
            return TokenKind::Attribute;
        }
        if m.annotation_meta.is_prefix_of(sc) || m.decorator_meta.is_prefix_of(sc) {
            is_in_annotation = true;
            continue;
        }
        if m.preprocessor_meta.is_prefix_of(sc) {
            is_in_preprocessor = true;
            continue;
        }

        // Functions
        if m.fn_name.is_prefix_of(sc) || m.fn_support.is_prefix_of(sc) || m.fn_var.is_prefix_of(sc)
        {
            return TokenKind::Function;
        }

        // Nginx location paths (`entity.name.context`)
        if m.context_name.is_prefix_of(sc) {
            return TokenKind::String;
        }

        // Properties / fields / GraphQL fields / CSS property names / variables / constants
        if m.property_support.is_prefix_of(sc)
            || m.property_meta.is_prefix_of(sc)
            || m.field_name.is_prefix_of(sc)
            || m.label_name.is_prefix_of(sc)
            || m.var_member.is_prefix_of(sc)
            || m.var_property.is_prefix_of(sc)
            || m.var_obj_property.is_prefix_of(sc)
            || m.var_other_readwrite_member.is_prefix_of(sc)
            || m.const_other.is_prefix_of(sc)
            || m.support_const.is_prefix_of(sc)
            || m.var_const.is_prefix_of(sc)
            || m.var_enum_member.is_prefix_of(sc)
            || m.var_stage.is_prefix_of(sc)
            || m.var_other.is_prefix_of(sc)
        {
            return TokenKind::Constant;
        }

        // Types / classes / structs / interfaces / SQL data types / GraphQL types
        if m.type_name.is_prefix_of(sc)
            || m.class_name.is_prefix_of(sc)
            || m.struct_name.is_prefix_of(sc)
            || m.enum_name.is_prefix_of(sc)
            || m.interface_name.is_prefix_of(sc)
            || m.trait_name.is_prefix_of(sc)
            || m.inherited_class.is_prefix_of(sc)
            || m.support_type.is_prefix_of(sc)
            || m.support_class.is_prefix_of(sc)
            || m.primitive_type.is_prefix_of(sc)
            || m.sql_storage_type.is_prefix_of(sc)
            || m.var_type.is_prefix_of(sc)
        {
            return TokenKind::Type;
        }

        // Logical word operators (`AND`, `OR`, `NOT` in SQL) & Dockerfile `ENTRYPOINT` -> Keyword
        if m.operator_logical_kw.is_prefix_of(sc) || m.operator_dockerfile_kw.is_prefix_of(sc) {
            return TokenKind::Keyword;
        }

        // Symbolic operators
        if m.operator_kw.is_prefix_of(sc) {
            return TokenKind::Operator;
        }

        // Keywords, booleans/null, storage modifiers, `self`/`this`
        if m.const_lang.is_prefix_of(sc)
            || m.const_bool.is_prefix_of(sc)
            || m.keyword.is_prefix_of(sc)
            || m.storage_type.is_prefix_of(sc)
            || m.storage_modifier.is_prefix_of(sc)
            || m.var_lang.is_prefix_of(sc)
        {
            return TokenKind::Keyword;
        }
    }

    if is_in_string {
        return TokenKind::String;
    }
    if leaf_is_punctuation {
        return TokenKind::Plain;
    }
    if is_in_annotation || is_in_preprocessor {
        return TokenKind::Attribute;
    }

    TokenKind::Plain
}

/// Highlight `source` using `syntect` + `two-face` (150+ TextMate grammars) with strict
/// performance safeguards so minified files or huge dumps can never stall a worker thread.
pub fn highlight_with_syntect(
    path: &str,
    source: &str,
    line_offsets: &[(usize, usize)],
    lines: &mut FileHighlights,
) -> bool {
    if source.is_empty()
        || source.len() > MAX_SYNTECT_BYTES
        || line_offsets.len() > MAX_SYNTECT_LINES
    {
        return false;
    }

    let first_line = line_offsets
        .first()
        .map(|&(start, len)| &source[start..(start + len)])
        .unwrap_or("");

    let ss = syntax_set();
    let Some(syntax) = find_syntax(ss, path, first_line) else {
        return false;
    };

    let m = matchers();
    let mut parse_state = ParseState::new(syntax);
    let mut scope_stack = ScopeStack::new();
    let started_at = Instant::now();
    let mut line_buf = String::with_capacity(256);

    for (line_idx, &(line_start, line_len)) in line_offsets.iter().enumerate() {
        // Check wall-clock budget periodically so adversarial regex input never hangs a thread.
        if line_idx & 0x7f == 0x7f && started_at.elapsed() > SYNTECT_TIME_BUDGET {
            break;
        }

        if line_len == 0 {
            let _ = parse_state.parse_line("\n", ss);
            continue;
        }

        // Skip minified/ultra-long lines to guarantee zero regex backtracking stalls.
        if line_len > MAX_SYNTECT_LINE_BYTES {
            continue;
        }

        let raw_line = &source[line_start..(line_start + line_len)];
        line_buf.clear();
        line_buf.push_str(raw_line);
        line_buf.push('\n');

        let Ok(ops) = parse_state.parse_line(&line_buf, ss) else {
            continue;
        };

        let mut prev_pos = 0usize;
        let out_line = &mut lines[line_idx];

        for (pos, op) in ops {
            let clamped = pos.min(line_len);
            if clamped > prev_pos {
                let kind = classify_scope_stack(&scope_stack, m);
                if kind != TokenKind::Plain {
                    if let Some(last) = out_line.last_mut()
                        && last.kind == kind
                        && last.range.end == prev_pos
                    {
                        last.range.end = clamped;
                    } else {
                        out_line.push(HighlightSpan {
                            range: prev_pos..clamped,
                            kind,
                        });
                    }
                }
            }
            let _ = scope_stack.apply(&op);
            prev_pos = clamped;
        }

        if prev_pos < line_len {
            let kind = classify_scope_stack(&scope_stack, m);
            if kind != TokenKind::Plain {
                if let Some(last) = out_line.last_mut()
                    && last.kind == kind
                    && last.range.end == prev_pos
                {
                    last.range.end = line_len;
                } else {
                    out_line.push(HighlightSpan {
                        range: prev_pos..line_len,
                        kind,
                    });
                }
            }
        }
    }

    true
}
