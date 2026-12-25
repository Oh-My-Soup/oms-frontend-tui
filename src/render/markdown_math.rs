//! LaTeX inline (`$...$`) and block (`$$...$$`) math formatting into clean Unicode typography.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use crate::{text_layout::wrap_plain_text, theme::OmsTheme};

/// Maximum recursion depth for nested LaTeX math constructs (`\frac`, `\sqrt`, `^`, `_`) (`CS-37`).
pub const MAX_LATEX_MATH_DEPTH: usize = 32;

/// Format a single LaTeX math expression into Unicode symbols, fractions, superscripts, and subscripts.
pub fn format_latex_math(input: &str) -> String {
    format_latex_math_inner(input, 0)
}

fn format_latex_math_inner(input: &str, depth: usize) -> String {
    let trimmed = input.trim();
    if depth >= MAX_LATEX_MATH_DEPTH {
        return trimmed.to_owned();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    let mut out = String::with_capacity(trimmed.len());
    let mut idx = 0usize;

    while let Some(&ch) = chars.get(idx) {
        if ch == '\\' {
            let (cmd, next_idx) = scan_latex_command(&chars, idx + 1);
            idx = next_idx;
            if cmd == "frac" {
                let (num, after_num) = scan_group(&chars, idx);
                let (den, after_den) = scan_group(&chars, after_num);
                idx = after_den;
                let num_fmt = format_latex_math_inner(&num, depth + 1);
                let den_fmt = format_latex_math_inner(&den, depth + 1);
                if let Some(vulgar) = vulgar_fraction(&num_fmt, &den_fmt) {
                    out.push(vulgar);
                } else {
                    out.push('(');
                    out.push_str(&num_fmt);
                    out.push_str(")/(");
                    out.push_str(&den_fmt);
                    out.push(')');
                }
            } else if cmd == "sqrt" {
                let (inner, after_inner) = scan_group(&chars, idx);
                idx = after_inner;
                out.push('√');
                out.push('(');
                out.push_str(&format_latex_math_inner(&inner, depth + 1));
                out.push(')');
            } else if let Some(sym) = latex_symbol(&cmd) {
                out.push_str(sym);
            } else if !cmd.is_empty() {
                out.push_str(&cmd);
            }
            continue;
        }
        if ch == '^' {
            let (group, next_idx) = scan_group(&chars, idx + 1);
            idx = next_idx;
            let formatted = format_latex_math_inner(&group, depth + 1);
            if let Some(sup) = to_superscript(&formatted) {
                out.push_str(&sup);
            } else {
                out.push_str("^(");
                out.push_str(&formatted);
                out.push(')');
            }
            continue;
        }
        if ch == '_' {
            let (group, next_idx) = scan_group(&chars, idx + 1);
            idx = next_idx;
            let formatted = format_latex_math_inner(&group, depth + 1);
            if let Some(sub) = to_subscript(&formatted) {
                out.push_str(&sub);
            } else {
                out.push_str("_(");
                out.push_str(&formatted);
                out.push(')');
            }
            continue;
        }
        if ch == '{' || ch == '}' {
            idx += 1;
            continue;
        }
        out.push(ch);
        idx += 1;
    }

    out
}

/// Render a `$$ ... $$` display math block with subtle border and italic accent styling.
pub(super) fn render_latex_block(
    theme: &OmsTheme,
    lines: &[String],
    inset: &str,
    width: usize,
) -> Vec<Line<'static>> {
    let term_bg = theme.terminal_bg.to_ratatui();
    let border_style = Style::default()
        .fg(theme.md_quote_border.to_ratatui())
        .bg(term_bg);
    let math_style = Style::default()
        .fg(theme.md_code.to_ratatui())
        .bg(term_bg)
        .add_modifier(Modifier::ITALIC);
    let inner = width.saturating_sub(inset.len() + 3).max(1);
    let bar = theme.symbols().quote_border;

    // A group can begin on one line and end on another, so the block is formatted as a whole.
    let source: Vec<&str> = lines.iter().map(|line| line.trim()).collect();
    let formatted = format_latex_math(&source.join("\n"));
    let mut out = Vec::new();
    for line in formatted.split('\n') {
        for part in wrap_plain_text(line, inner) {
            out.push(Line::from(vec![
                Span::styled(format!("{inset}{bar} "), border_style),
                Span::styled(part, math_style),
            ]));
        }
    }
    out
}

fn scan_latex_command(chars: &[char], start: usize) -> (String, usize) {
    let mut cmd = String::new();
    let mut idx = start;
    if let Some(&first) = chars.get(idx) {
        if !first.is_ascii_alphabetic() {
            cmd.push(first);
            return (cmd, idx + 1);
        }
    }
    while let Some(&ch) = chars.get(idx).filter(|cand| cand.is_ascii_alphabetic()) {
        cmd.push(ch);
        idx += 1;
    }
    (cmd, idx)
}

fn scan_group(chars: &[char], mut idx: usize) -> (String, usize) {
    while chars.get(idx).is_some_and(|ch| ch.is_whitespace()) {
        idx += 1;
    }
    if chars.get(idx) != Some(&'{') {
        return match chars.get(idx) {
            Some(&ch) => (ch.to_string(), idx + 1),
            None => (String::new(), idx),
        };
    }
    idx += 1;
    let mut depth = 1usize;
    let mut inner = String::new();
    while let Some(&ch) = chars.get(idx) {
        idx += 1;
        if ch == '{' {
            depth = depth.saturating_add(1);
            inner.push(ch);
        } else if ch == '}' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                break;
            }
            inner.push(ch);
        } else {
            inner.push(ch);
        }
    }
    (inner, idx)
}

fn latex_symbol(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" | "varepsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" => "θ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" => "π",
        "rho" => "ρ",
        "sigma" => "σ",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" | "varphi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        "sum" => "∑",
        "prod" => "∏",
        "int" => "∫",
        "infty" => "∞",
        "pm" => "±",
        "mp" => "∓",
        "times" => "×",
        "cdot" => "·",
        "div" => "÷",
        "le" | "leq" => "≤",
        "ge" | "geq" => "≥",
        "ne" | "neq" => "≠",
        "approx" => "≈",
        "equiv" => "≡",
        "to" | "rightarrow" => "→",
        "leftarrow" => "←",
        "Rightarrow" => "⇒",
        "Leftarrow" => "⇐",
        "iff" | "Leftrightarrow" => "⇔",
        "in" => "∈",
        "notin" => "∉",
        "subset" => "⊂",
        "subseteq" => "⊆",
        "cup" => "∪",
        "cap" => "∩",
        "forall" => "∀",
        "exists" => "∃",
        "partial" => "∂",
        "nabla" => "∇",
        "emptyset" => "∅",
        "dots" | "ldots" => "…",
        "cdots" => "⋯",
        "quad" | "," | ";" | " " => " ",
        _ => return None,
    })
}

fn vulgar_fraction(num: &str, den: &str) -> Option<char> {
    Some(match (num.trim(), den.trim()) {
        ("1", "2") => '½',
        ("1", "3") => '⅓',
        ("2", "3") => '⅔',
        ("1", "4") => '¼',
        ("3", "4") => '¾',
        ("1", "5") => '⅕',
        ("2", "5") => '⅖',
        ("3", "5") => '⅗',
        ("4", "5") => '⅘',
        ("1", "6") => '⅙',
        ("5", "6") => '⅚',
        ("1", "8") => '⅛',
        ("3", "8") => '⅜',
        ("5", "8") => '⅝',
        ("7", "8") => '⅞',
        _ => return None,
    })
}

fn to_superscript(text: &str) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        let mapped = match ch {
            '0' => '⁰',
            '1' => '¹',
            '2' => '²',
            '3' => '³',
            '4' => '⁴',
            '5' => '⁵',
            '6' => '⁶',
            '7' => '⁷',
            '8' => '⁸',
            '9' => '⁹',
            '+' => '⁺',
            '-' => '⁻',
            '=' => '⁼',
            '(' => '⁽',
            ')' => '⁾',
            'n' => 'ⁿ',
            'i' => 'ⁱ',
            _ => return None,
        };
        out.push(mapped);
    }
    Some(out)
}

fn to_subscript(text: &str) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        let mapped = match ch {
            '0' => '₀',
            '1' => '₁',
            '2' => '₂',
            '3' => '₃',
            '4' => '₄',
            '5' => '₅',
            '6' => '₆',
            '7' => '₇',
            '8' => '₈',
            '9' => '₉',
            '+' => '₊',
            '-' => '₋',
            '=' => '₌',
            '(' => '₍',
            ')' => '₎',
            'a' => 'ₐ',
            'e' => 'ₑ',
            'i' => 'ᵢ',
            'o' => 'ₒ',
            'r' => 'ᵣ',
            'u' => 'ᵤ',
            'v' => 'ᵥ',
            'x' => 'ₓ',
            _ => return None,
        };
        out.push(mapped);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_greek_operators_fractions_and_scripts() {
        assert_eq!(
            format_latex_math(r"\alpha^2 + \beta_0 = \frac{1}{2}"),
            "α² + β₀ = ½"
        );
        assert_eq!(
            format_latex_math(r"\sum_{i=1}^{n} x_i \le \infty"),
            "∑ᵢ₌₁ⁿ xᵢ ≤ ∞"
        );
        assert_eq!(format_latex_math(r"\sqrt{x^2 + 1}"), "√(x² + 1)");
    }

    #[test]
    fn a_group_can_go_over_several_lines_of_a_block() {
        let lines = [r"a = \frac{1}{", "2}", "b = 3"].map(str::to_owned);
        let rendered = render_latex_block(&OmsTheme::dark(), &lines, "", 40);
        let texts: Vec<_> = rendered
            .iter()
            .map(|line| line.spans[1].content.as_ref())
            .collect();
        assert_eq!(texts, ["a = ½", "b = 3"]);
    }
}
