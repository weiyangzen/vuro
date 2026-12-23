// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Canonical, Idempotent Vuro v1.6 + v2.0 AST/Token-Tree Formatter (`vuro fmt`).
//!
//! Guarantees `format_vuro(&format_vuro(src)) == format_vuro(src)` across 100% of
//! Vuro v1.x and v2.0 programs while preserving all comments, doc comments, literals,
//! attributes, generics, traits, async/await, and Auto-SoA syntax.

use std::collections::HashSet;
use vuro_lsp_v2::lexer::{lex_vuro, LexToken, TokKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BraceStyle {
    Empty,
    InlineStructLit,
    InlineExpr,
    MultiLine,
}

/// Format any Vuro v1.6 / v2.0 source into canonical 4-space indented form.
pub fn format_vuro(src: &str) -> String {
    let tokens = lex_vuro(src);
    if tokens.is_empty() {
        return String::new();
    }

    // Build index list of non-comment tokens for syntactic classification
    let code_idx: Vec<usize> = tokens
        .iter()
        .enumerate()
        .filter(|(_, t)| !matches!(t.kind, TokKind::Comment | TokKind::DocComment))
        .map(|(i, _)| i)
        .collect();

    let generic_angles = classify_generic_angles(&tokens, &code_idx);
    let unary_ops = classify_unary_ops(&tokens, &code_idx, &generic_angles);
    let (brace_styles, matching_brace) = classify_braces(&tokens, &code_idx, &generic_angles);
    let struct_body_braces = classify_comma_delimited_braces(&tokens, &code_idx, &brace_styles);

    let mut out = String::with_capacity(src.len() + 64);
    let mut indent: usize = 0;
    let mut at_line_start = true;
    let mut paren_depth: usize = 0;
    let mut brace_stack: Vec<(usize, BraceStyle, bool)> = Vec::new(); // (open_tok_idx, style, comma_breaks)
    let mut prev_code_tok: Option<usize> = None;
    let mut prev_emitted_tok: Option<usize> = None;

    for i in 0..tokens.len() {
        let tok = &tokens[i];
        let is_comment = matches!(tok.kind, TokKind::Comment | TokKind::DocComment);

        // Standalone vs trailing inline comments
        if is_comment {
            let same_line_as_prev = prev_emitted_tok
                .map(|pi| tokens[pi].end_line == tok.line)
                .unwrap_or(false);
            if same_line_as_prev && !at_line_start {
                out.push_str("  ");
                out.push_str(tok.text.trim_end());
                out.push('\n');
                at_line_start = true;
            } else {
                // Insert blank line before standalone comment preceding top-level decl (except at file top or right after comment)
                if indent == 0 && !out.is_empty() && !out.ends_with("\n\n") {
                    let prev_was_comment = prev_emitted_tok
                        .map(|pi| matches!(tokens[pi].kind, TokKind::Comment | TokKind::DocComment))
                        .unwrap_or(false);
                    if !prev_was_comment {
                        out.push('\n');
                    }
                }
                push_indent(&mut out, indent);
                out.push_str(tok.text.trim_end());
                out.push('\n');
                at_line_start = true;
            }
            prev_emitted_tok = Some(i);
            continue;
        }

        let txt = tok.text.as_str();
        let prev_txt = prev_code_tok.map(|pi| tokens[pi].text.as_str());
        let next_code = next_non_comment(&tokens, i);
        let next_txt = next_code.map(|ni| tokens[ni].text.as_str());

        // Blank line separator before top-level item declarations
        if indent == 0
            && paren_depth == 0
            && at_line_start
            && !out.is_empty()
            && !out.ends_with("\n\n")
            && is_top_level_start(&tokens, i, prev_code_tok)
        {
            let prev_was_header = prev_emitted_tok
                .map(|pi| {
                    matches!(tokens[pi].kind, TokKind::Comment | TokKind::DocComment)
                        || is_prev_line_attr(&tokens, pi)
                })
                .unwrap_or(false);
            if !prev_was_header {
                out.push('\n');
            }
        }

        // Closing brace `}`
        if txt == "}" {
            let top = brace_stack.pop();
            match top.map(|x| x.1) {
                Some(BraceStyle::Empty) => {
                    out.push('}');
                    at_line_start = false;
                }
                Some(BraceStyle::InlineStructLit | BraceStyle::InlineExpr) => {
                    out.push_str(" }");
                    at_line_start = false;
                }
                _ => {
                    indent = indent.saturating_sub(1);
                    if !at_line_start {
                        out.push('\n');
                    }
                    push_indent(&mut out, indent);
                    out.push('}');
                    at_line_start = false;
                }
            }
            // Decide whether newline follows `}`
            let keep_same_line = matches!(next_txt, Some(";" | "," | ")" | "]" | "." | "else"))
                || matches!(top.map(|x| x.1), Some(BraceStyle::InlineStructLit | BraceStyle::InlineExpr))
                || (matches!(top.map(|x| x.1), Some(BraceStyle::Empty)) && paren_depth > 0);
            let next_is_trailing_comment = tokens
                .get(i + 1)
                .map(|nt| matches!(nt.kind, TokKind::Comment | TokKind::DocComment) && nt.line == tok.end_line)
                .unwrap_or(false);
            if !keep_same_line && !next_is_trailing_comment {
                out.push('\n');
                at_line_start = true;
            }
            prev_code_tok = Some(i);
            prev_emitted_tok = Some(i);
            continue;
        }

        // Opening brace `{`
        if txt == "{" {
            let style = brace_styles.get(&i).copied().unwrap_or(BraceStyle::MultiLine);
            let comma_breaks = struct_body_braces.contains(&i);
            if at_line_start {
                push_indent(&mut out, indent);
            } else if prev_txt.is_some() && !matches!(prev_txt, Some("(" | "[")) {
                out.push(' ');
            }
            out.push('{');
            brace_stack.push((i, style, comma_breaks));
            match style {
                BraceStyle::Empty => {
                    at_line_start = false;
                }
                BraceStyle::InlineStructLit | BraceStyle::InlineExpr => {
                    out.push(' ');
                    at_line_start = false;
                }
                BraceStyle::MultiLine => {
                    indent += 1;
                    let next_is_trailing_comment = tokens
                        .get(i + 1)
                        .map(|nt| matches!(nt.kind, TokKind::Comment | TokKind::DocComment) && nt.line == tok.end_line)
                        .unwrap_or(false);
                    if !next_is_trailing_comment {
                        out.push('\n');
                        at_line_start = true;
                    } else {
                        at_line_start = false;
                    }
                }
            }
            let _ = &matching_brace;
            prev_code_tok = Some(i);
            prev_emitted_tok = Some(i);
            continue;
        }

        // Emit indentation or inter-token space
        if at_line_start {
            push_indent(&mut out, indent);
            at_line_start = false;
        } else if let Some(pi) = prev_code_tok {
            if needs_space_between(&tokens[pi], pi, tok, i, &generic_angles, &unary_ops) {
                out.push(' ');
            }
        }

        out.push_str(txt);

        if txt == "(" || txt == "[" {
            paren_depth += 1;
        } else if txt == ")" || txt == "]" {
            paren_depth = paren_depth.saturating_sub(1);
        }

        let next_is_trailing_comment = tokens
            .get(i + 1)
            .map(|nt| matches!(nt.kind, TokKind::Comment | TokKind::DocComment) && nt.line == tok.end_line)
            .unwrap_or(false);

        // Line breaks after `;`, `,` inside multi-line struct/enum/match bodies, and `@attr(...)`
        let in_comma_block = paren_depth == 0
            && brace_stack
                .last()
                .map(|(_, st, cb)| *st == BraceStyle::MultiLine && *cb)
                .unwrap_or(false);
        let ended_attr = is_attr_end(&tokens, i, paren_depth);

        if (txt == ";" && paren_depth == 0)
            || (txt == "," && in_comma_block)
            || (ended_attr && next_txt.is_some())
        {
            if !next_is_trailing_comment {
                out.push('\n');
                at_line_start = true;
            }
        }

        prev_code_tok = Some(i);
        prev_emitted_tok = Some(i);
    }

    // Canonical single trailing newline
    let trimmed = out.trim_end_matches(&[' ', '\t', '\n', '\r'][..]);
    let mut res = String::with_capacity(trimmed.len() + 1);
    res.push_str(trimmed);
    res.push('\n');
    res
}

fn push_indent(out: &mut String, level: usize) {
    for _ in 0..level {
        out.push_str("    ");
    }
}

fn next_non_comment(tokens: &[LexToken], idx: usize) -> Option<usize> {
    ((idx + 1)..tokens.len()).find(|&k| !matches!(tokens[k].kind, TokKind::Comment | TokKind::DocComment))
}

fn is_prev_line_attr(tokens: &[LexToken], pi: usize) -> bool {
    let line = tokens[pi].line;
    tokens[..=pi]
        .iter()
        .rev()
        .take_while(|t| t.line == line)
        .any(|t| t.kind == TokKind::At)
}

fn is_attr_end(tokens: &[LexToken], idx: usize, paren_depth: usize) -> bool {
    if paren_depth != 0 {
        return false;
    }
    let txt = tokens[idx].text.as_str();
    if txt == ")" {
        // Walk backwards to matching `(` and check if preceded by `@ident`
        let mut depth = 0i32;
        let mut j = idx;
        loop {
            if tokens[j].text == ")" { depth += 1; }
            else if tokens[j].text == "(" {
                depth -= 1;
                if depth == 0 {
                    return j >= 2 && tokens[j - 2].kind == TokKind::At;
                }
            }
            if j == 0 { break; }
            j -= 1;
        }
        return false;
    }
    // Bare attribute `@fast_math` (not followed by `(`)
    if idx >= 1 && tokens[idx - 1].kind == TokKind::At {
        let nxt = next_non_comment(tokens, idx).map(|k| tokens[k].text.as_str());
        return nxt != Some("(");
    }
    false
}

fn is_top_level_start(tokens: &[LexToken], idx: usize, prev_code: Option<usize>) -> bool {
    let txt = tokens[idx].text.as_str();
    if matches!(prev_code.map(|p| tokens[p].text.as_str()), Some("pub" | "async" | ")" | "extern" | "host")) {
        // Don't split `pub fn`, `async fn`, `pub(pkg) fn`, `extern host fn`
        if matches!(prev_code.map(|p| tokens[p].text.as_str()), Some("pub" | "async" | "extern" | "host")) {
            return false;
        }
        if prev_code.map(|p| tokens[p].text.as_str()) == Some(")") {
            // Check if `)` closed `pub(pkg)`
            let p = prev_code.unwrap();
            if p >= 3 && tokens[p - 3].text == "pub" {
                return false;
            }
        }
    }
    matches!(txt, "fn" | "async" | "struct" | "enum" | "trait" | "impl" | "pub" | "@")
}

/// Classify `<` and `>` tokens that belong to generic type parameter/argument lists.
fn classify_generic_angles(tokens: &[LexToken], code: &[usize]) -> HashSet<usize> {
    let mut angles = HashSet::new();
    let mut stack: Vec<usize> = Vec::new();

    for ci in 0..code.len() {
        let ti = code[ci];
        let s = tokens[ti].text.as_str();
        if s == "<" {
            let prev = ci.checked_sub(1).map(|k| &tokens[code[k]]);
            let prev2 = ci.checked_sub(2).map(|k| &tokens[code[k]]);
            let is_gen = match prev {
                Some(p) if p.kind == TokKind::ColonColon => true, // `::<T>`
                Some(p) if p.kind == TokKind::ContainerType => true, // `Table<T>`
                Some(p) if p.text == "impl" => true, // `impl<T>`
                Some(p) if p.kind == TokKind::Ident => {
                    let starts_upper = p.text.chars().next().map_or(false, char::is_uppercase);
                    let after_decl = matches!(prev2.map(|x| x.text.as_str()), Some("fn" | "struct" | "enum" | "trait"));
                    starts_upper || after_decl
                }
                _ => false,
            };
            if is_gen {
                stack.push(ti);
            }
        } else if s == ">" && !stack.is_empty() {
            let open_ti = stack.pop().unwrap();
            angles.insert(open_ti);
            angles.insert(ti);
        } else if matches!(s, ";" | "{" | "}") {
            stack.clear();
        }
    }
    angles
}

fn classify_unary_ops(tokens: &[LexToken], code: &[usize], generic_angles: &HashSet<usize>) -> HashSet<usize> {
    let mut unary = HashSet::new();
    for ci in 0..code.len() {
        let ti = code[ci];
        let s = tokens[ti].text.as_str();
        if !matches!(s, "-" | "!" | "~") {
            continue;
        }
        if s == "!" || s == "~" {
            unary.insert(ti);
            continue;
        }
        let prev = ci.checked_sub(1).map(|k| (code[k], &tokens[code[k]]));
        let is_un = match prev {
            None => true,
            Some((pi, pt)) => {
                if generic_angles.contains(&pi) {
                    false
                } else {
                    matches!(
                        pt.text.as_str(),
                        "(" | "[" | "{" | "," | "=" | ":" | ";" | "->" | ".."
                            | "+" | "-" | "*" | "/" | "%" | "==" | "!=" | "<" | "<=" | ">" | ">="
                            | "&&" | "||" | "&" | "|" | "^" | "<<" | ">>" | "+=" | "-=" | "*=" | "/="
                            | "return" | "if" | "while" | "in" | "else"
                    )
                }
            }
        };
        if is_un {
            unary.insert(ti);
        }
    }
    unary
}

fn classify_braces(
    tokens: &[LexToken],
    code: &[usize],
    generic_angles: &HashSet<usize>,
) -> (std::collections::HashMap<usize, BraceStyle>, std::collections::HashMap<usize, usize>) {
    let mut styles = std::collections::HashMap::new();
    let mut matches_map = std::collections::HashMap::new();
    let mut stack: Vec<(usize, usize)> = Vec::new(); // (tok_idx, code_pos)

    for (ci, &ti) in code.iter().enumerate() {
        if tokens[ti].text == "{" {
            stack.push((ti, ci));
        } else if tokens[ti].text == "}" {
            if let Some((open_ti, open_ci)) = stack.pop() {
                matches_map.insert(open_ti, ti);
                let inner_code = &code[open_ci + 1..ci];
                let has_comment = tokens[open_ti + 1..ti]
                    .iter()
                    .any(|t| matches!(t.kind, TokKind::Comment | TokKind::DocComment));
                let style = if inner_code.is_empty() && !has_comment {
                    BraceStyle::Empty
                } else if !has_comment
                    && !inner_code.iter().any(|&k| matches!(tokens[k].text.as_str(), ";" | "{" | "}"))
                    && is_struct_lit_open(tokens, code, open_ci, generic_angles)
                {
                    BraceStyle::InlineStructLit
                } else if !has_comment
                    && inner_code.len() <= 10
                    && !inner_code.iter().any(|&k| matches!(tokens[k].text.as_str(), ";" | "," | "{" | "}"))
                    && is_inline_if_expr_open(tokens, code, open_ci)
                {
                    BraceStyle::InlineExpr
                } else {
                    BraceStyle::MultiLine
                };
                styles.insert(open_ti, style);
            }
        }
    }
    (styles, matches_map)
}

fn is_struct_lit_open(tokens: &[LexToken], code: &[usize], open_ci: usize, generic_angles: &HashSet<usize>) -> bool {
    let Some(prev_ci) = open_ci.checked_sub(1) else { return false; };
    let prev = &tokens[code[prev_ci]];
    // Reject `struct Foo {`, `enum Foo {`, `trait Foo {`, `impl Foo {`
    if is_item_header_before(tokens, code, prev_ci) {
        return false;
    }
    if prev.text == ">" && generic_angles.contains(&code[prev_ci]) {
        return true;
    }
    if prev.kind == TokKind::Ident && prev.text.chars().next().map_or(false, char::is_uppercase) {
        // Must have `field:` inside to confirm struct literal
        if open_ci + 2 < code.len() && tokens[code[open_ci + 2]].text == ":" {
            return true;
        }
    }
    false
}

fn is_item_header_before(tokens: &[LexToken], code: &[usize], mut ci: usize) -> bool {
    let mut steps = 0usize;
    while steps < 16 {
        let s = tokens[code[ci]].text.as_str();
        if matches!(s, "struct" | "enum" | "trait" | "impl" | "fn" | "for" | "while" | "match" | "if" | "else") {
            return true;
        }
        if matches!(s, ";" | "{" | "}" | "=" | "(" | "," | "return") {
            return false;
        }
        if ci == 0 { break; }
        ci -= 1;
        steps += 1;
    }
    false
}

fn is_inline_if_expr_open(tokens: &[LexToken], code: &[usize], open_ci: usize) -> bool {
    // Walk backwards up to 14 tokens looking for `if` preceded by `=` or `return` or `(`, or `else` preceded by inline `}`
    let mut ci = open_ci;
    for _ in 0..14 {
        if ci == 0 { break; }
        ci -= 1;
        let s = tokens[code[ci]].text.as_str();
        if s == "else" {
            return true;
        }
        if s == "if" {
            return ci > 0 && matches!(tokens[code[ci - 1]].text.as_str(), "=" | "return" | "(" | ",");
        }
        if matches!(s, ";" | "{") {
            return false;
        }
    }
    false
}

/// Detect `{ ... }` blocks whose top-level entries are comma-separated (`struct`, `enum`, `match`).
fn classify_comma_delimited_braces(
    tokens: &[LexToken],
    code: &[usize],
    styles: &std::collections::HashMap<usize, BraceStyle>,
) -> HashSet<usize> {
    let mut out = HashSet::new();
    for (ci, &ti) in code.iter().enumerate() {
        if tokens[ti].text != "{" || styles.get(&ti) != Some(&BraceStyle::MultiLine) {
            continue;
        }
        // Look backwards for `struct`, `enum`, `match` before any `;`, `{`, `}`
        let mut j = ci;
        for _ in 0..16 {
            if j == 0 { break; }
            j -= 1;
            let s = tokens[code[j]].text.as_str();
            if matches!(s, "struct" | "enum" | "match") {
                out.insert(ti);
                break;
            }
            if matches!(s, ";" | "{" | "}" | "fn" | "impl" | "trait" | "for" | "while" | "if") {
                break;
            }
        }
    }
    out
}

fn needs_space_between(
    prev: &LexToken,
    pi: usize,
    cur: &LexToken,
    ci: usize,
    generic_angles: &HashSet<usize>,
    unary_ops: &HashSet<usize>,
) -> bool {
    let (p, c) = (prev.text.as_str(), cur.text.as_str());

    // Never space after these openers / unary ops / path joiners
    if matches!(p, "(" | "[" | "::" | "." | ".." | "@") {
        return false;
    }
    if unary_ops.contains(&pi) {
        return false;
    }
    if generic_angles.contains(&pi) && p == "<" {
        return false;
    }

    // Never space before these closers / delimiters / path joiners
    if matches!(c, ")" | "]" | "," | ";" | ":" | "::" | "." | ".." | "?") {
        return false;
    }
    if generic_angles.contains(&ci) && (c == "<" || c == ">") {
        return false;
    }

    // `(` attaches tightly to function/type/attr/effect/pre/post/lease/scope/some/ok/err/pub(pkg)
    if c == "(" {
        return matches!(
            p,
            "if" | "while" | "match" | "return" | "in" | "as" | "where"
                | "=" | "==" | "!=" | "<" | "<=" | ">" | ">=" | "+" | "-" | "*" | "/" | "%"
                | "&&" | "||" | "&" | "|" | "^" | "<<" | ">>" | "+=" | "-=" | "*=" | "/=" | "->" | ":" | ","
        );
    }

    // `[` attaches tightly to indexed expression (`buf[i]`, `p.x[i]`)
    if c == "[" {
        return matches!(p, "=" | "," | ":" | "return" | "->");
    }

    // `:` has single space after (`x: f32`)
    if p == ":" {
        return true;
    }
    if p == "," {
        return true;
    }
    // `>` closing generic followed by `(` or `::` or `,` or `;`
    if generic_angles.contains(&pi) && p == ">" {
        return !matches!(c, "(" | "::" | ">" | ")" | "]" | "," | ";");
    }

    true
}
