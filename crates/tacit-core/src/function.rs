//! What a function and its comment look like in each language, so that rules
//! do not need to know.

use ast_grep_core::Node;
use ast_grep_core::tree_sitter::StrDoc;
use ast_grep_language::SupportLang;

pub type SyntaxNode<'t> = Node<'t, StrDoc<SupportLang>>;

/// Syntax node kinds that are a function or method. Empty when Tacit cannot
/// find functions in the language.
fn function_kinds(language: SupportLang) -> &'static [&'static str] {
    use SupportLang::*;
    match language {
        Bash | C | Cpp | Python | Scala => &["function_definition"],
        CSharp => &[
            "constructor_declaration",
            "local_function_statement",
            "method_declaration",
            "operator_declaration",
        ],
        Dart | Go => &["function_declaration", "method_declaration"],
        // `def` is an ordinary macro call; see `is_function`.
        Elixir => &["call"],
        Haskell => &["function"],
        Java => &["constructor_declaration", "method_declaration"],
        // The last three hold `const f = () => ...`; see `is_function`.
        JavaScript | Tsx | TypeScript => &[
            "function_declaration",
            "generator_function_declaration",
            "method_definition",
            "field_definition",
            "public_field_definition",
            "variable_declarator",
        ],
        Kotlin => &["function_declaration", "secondary_constructor"],
        Lua | Zig => &["function_declaration"],
        Php => &["function_definition", "method_declaration"],
        Ruby => &["method", "singleton_method"],
        Rust => &["function_item"],
        Solidity => &[
            "constructor_definition",
            "function_definition",
            "modifier_definition",
        ],
        Swift => &["function_declaration", "init_declaration"],
        _ => &[],
    }
}

pub fn has_functions(language: SupportLang) -> bool {
    !function_kinds(language).is_empty()
}

pub fn is_function(node: &SyntaxNode) -> bool {
    let kind = node.kind();
    if !node.is_named() || !function_kinds(*node.lang()).contains(&kind.as_ref()) {
        return false;
    }
    match kind.as_ref() {
        "call" => node.field("target").is_some_and(|target| {
            matches!(
                target.text().as_ref(),
                "def" | "defp" | "defmacro" | "defmacrop"
            )
        }),
        "field_definition" | "public_field_definition" | "variable_declarator" => {
            node.field("value").is_some_and(|value| {
                matches!(
                    value.kind().as_ref(),
                    "arrow_function" | "function_expression" | "generator_function"
                )
            })
        }
        // Haskell uses the same kind for the type `a -> b`.
        "function" => node
            .parent()
            .is_none_or(|parent| parent.kind().contains("declarations")),
        _ => true,
    }
}

/// Where a function's code begins, as a byte offset and a 1-based line: at
/// the comment directly above it, if it has one, since that belongs to it.
pub fn start_with_comment(function: &SyntaxNode, source: &str) -> (usize, usize) {
    let above = comments_above(function, source);
    let first = above.first().unwrap_or(function);
    (first.range().start, first.start_pos().line() + 1)
}

/// The unbroken run of comments directly above `function`, top to bottom.
fn comments_above<'t>(function: &SyntaxNode<'t>, source: &str) -> Vec<SyntaxNode<'t>> {
    // Comments sit next to the outermost node that starts on this line, e.g.
    // the `export` statement around a function, or next to its decorators.
    let mut anchor = function.clone();
    while let Some(parent) = anchor.parent() {
        let same_line = parent.start_pos().line() == anchor.start_pos().line();
        if parent.parent().is_none() || !(same_line || parent.kind() == "decorated_definition") {
            break;
        }
        anchor = parent;
    }

    let mut comments = Vec::new();
    let mut next_line = anchor.start_pos().line();
    loop {
        let Some(sibling) = anchor.prev() else {
            // First in its block: the comment may be just outside the block.
            match anchor.parent() {
                Some(parent) if parent.start_pos().line() == next_line => anchor = parent,
                _ => break,
            }
            continue;
        };
        let start = sibling.start_pos().line();
        // Some grammars include the line break in a line comment.
        let end = start + sibling.text().trim_end().matches('\n').count();
        if end + 1 < next_line {
            break;
        }
        let kind = sibling.kind();
        if kind.contains("comment") {
            let offset = sibling.range().start;
            let line_start = source[..offset].rfind('\n').map_or(0, |i| i + 1);
            // A comment after code on the same line is about that code.
            if !source[line_start..offset].trim().is_empty() {
                break;
            }
            comments.push(sibling.clone());
        } else if !matches!(kind.as_ref(), "attribute_item" | "decorator" | "signature") {
            // Those three belong to the function and may follow its comment.
            break;
        }
        next_line = start;
        anchor = sibling;
    }
    comments.reverse();
    comments
}
