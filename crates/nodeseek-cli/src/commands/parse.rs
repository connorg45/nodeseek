//! `nodeseek parse` — dump a file's syntax tree.
//!
//! The debugging aid that makes patterns writable: node kinds are the vocabulary
//! the matcher speaks, and this is how you find out what they are.

use crate::cli::ParseArgs;
use crate::exit::ExitCode;
use crate::walk::read_source;
use nodeseek_core::{Language, NodeSeekError};
use serde::Serialize;
use std::io::Write;
use tree_sitter::{Node, Parser};

#[derive(Debug, Serialize)]
struct JsonNode<'a> {
    kind: &'a str,
    named: bool,
    start_byte: usize,
    end_byte: usize,
    start_row: usize,
    start_column: usize,
    end_row: usize,
    end_column: usize,
    /// Present only for leaves, where the token text is what matching compares.
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    children: Vec<JsonNode<'a>>,
}

pub fn run(args: ParseArgs) -> Result<ExitCode, NodeSeekError> {
    let language = match &args.lang {
        Some(name) => name.parse::<Language>()?,
        None => Language::from_path(&args.file)
            .ok_or_else(|| NodeSeekError::UndeterminedLanguage(args.file.clone()))?,
    };

    let source = read_source(&args.file).ok_or_else(|| {
        NodeSeekError::io(
            &args.file,
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "not readable as UTF-8 text",
            ),
        )
    })?;

    let mut parser = Parser::new();
    parser
        .set_language(&language.ts_language())
        .map_err(|source| NodeSeekError::GrammarLoad {
            language: language.name(),
            source,
        })?;
    let tree = parser
        .parse(&source, None)
        .ok_or(NodeSeekError::ParseFailed {
            language: language.name(),
        })?;

    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());
    let root = tree.root_node();

    if args.json {
        let node = to_json(root, &source);
        let text = serde_json::to_string_pretty(&node)
            .map_err(|e| NodeSeekError::io(&args.file, std::io::Error::other(e)))?;
        writeln!(out, "{text}").ok();
    } else {
        write_sexp(&mut out, root, &source, 0);
    }

    out.flush().ok();
    Ok(ExitCode::Success)
}

fn to_json<'a>(node: Node<'_>, source: &'a str) -> JsonNode<'a> {
    let mut cursor = node.walk();
    let children: Vec<JsonNode<'a>> = node
        .children(&mut cursor)
        .map(|child| to_json(child, source))
        .collect();

    JsonNode {
        kind: node.kind(),
        named: node.is_named(),
        start_byte: node.start_byte(),
        end_byte: node.end_byte(),
        start_row: node.start_position().row,
        start_column: node.start_position().column,
        end_row: node.end_position().row,
        end_column: node.end_position().column,
        text: children
            .is_empty()
            .then(|| source.get(node.start_byte()..node.end_byte()))
            .flatten(),
        children,
    }
}

fn write_sexp(out: &mut impl Write, node: Node<'_>, source: &str, depth: usize) {
    let indent = "  ".repeat(depth);
    let position = format!(
        "{}:{}",
        node.start_position().row + 1,
        node.start_position().column + 1
    );

    let mut cursor = node.walk();
    let children: Vec<Node<'_>> = node.children(&mut cursor).collect();

    if children.is_empty() {
        let text = source
            .get(node.start_byte()..node.end_byte())
            .unwrap_or_default();
        writeln!(out, "{indent}({} {position} {text:?})", node.kind()).ok();
    } else {
        writeln!(out, "{indent}({} {position}", node.kind()).ok();
        for child in children {
            write_sexp(out, child, source, depth + 1);
        }
        writeln!(out, "{indent})").ok();
    }
}
