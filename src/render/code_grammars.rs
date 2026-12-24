//! Grammar-based syntax tokenizers covering all 11 wave-1 languages (`Rust`, `TypeScript`,
//! `JavaScript`, `Python`, `Go`, `Shell`, `JSON`, `TOML`, `YAML`, `SQL`, `Diff`) and mapping
//! tokens onto all 7 `OmsTheme` syntax colors (`P0-26`).

use ratatui::style::Style;

use crate::theme::OmsTheme;

/// Supported fenced code languages with dedicated grammar rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeLanguage {
    Rust,
    TypeScript,
    JavaScript,
    Python,
    Go,
    Shell,
    Json,
    Toml,
    Yaml,
    Sql,
    Diff,
    Plain,
}

impl CodeLanguage {
    /// Resolve a Markdown fence language tag into a [`CodeLanguage`].
    pub fn parse(raw: &str) -> Self {
        let head = raw
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        match head.as_str() {
            "rs" | "rust" => Self::Rust,
            "ts" | "tsx" | "typescript" => Self::TypeScript,
            "js" | "jsx" | "javascript" | "mjs" | "cjs" => Self::JavaScript,
            "py" | "python" | "py3" => Self::Python,
            "go" | "golang" => Self::Go,
            "sh" | "bash" | "zsh" | "shell" | "fish" => Self::Shell,
            "json" | "jsonc" | "jsonl" => Self::Json,
            "toml" => Self::Toml,
            "yaml" | "yml" => Self::Yaml,
            "sql" | "postgres" | "postgresql" | "sqlite" | "mysql" => Self::Sql,
            "diff" | "patch" => Self::Diff,
            _ => Self::Plain,
        }
    }

    const fn uses_hash_comments(self) -> bool {
        matches!(self, Self::Python | Self::Shell | Self::Toml | Self::Yaml)
    }

    const fn uses_slash_comments(self) -> bool {
        matches!(
            self,
            Self::Rust | Self::TypeScript | Self::JavaScript | Self::Go | Self::Json
        )
    }

    const fn uses_block_comments(self) -> bool {
        matches!(
            self,
            Self::Rust | Self::TypeScript | Self::JavaScript | Self::Go | Self::Sql
        )
    }

    const fn uses_dash_comments(self) -> bool {
        matches!(self, Self::Sql)
    }
}

/// Token classification mapped cleanly onto all 7 `OmsTheme` syntax colors + diff accents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxTokenKind {
    Comment,
    Keyword,
    Function,
    Variable,
    String,
    Number,
    Type,
    Plain,
    DiffAdd,
    DiffDel,
    DiffHunk,
    DiffHeader,
}

impl SyntaxTokenKind {
    /// Resolve this token kind into a themed `ratatui::style::Style` using all 7 syntax colors.
    pub fn style(self, theme: &OmsTheme) -> Style {
        let term_bg = theme.terminal_bg.to_ratatui();
        let fg = match self {
            Self::Comment => theme.syntax_comment,
            Self::Keyword => theme.syntax_keyword,
            Self::Function => theme.syntax_function,
            Self::Variable => theme.syntax_variable,
            Self::String => theme.syntax_string,
            Self::Number => theme.syntax_number,
            Self::Type => theme.syntax_type,
            Self::Plain => theme.md_code_block,
            Self::DiffAdd => theme.tool_diff_added,
            Self::DiffDel => theme.tool_diff_removed,
            Self::DiffHunk => theme.border_accent,
            Self::DiffHeader => theme.accent,
        };
        Style::default().fg(fg.to_ratatui()).bg(term_bg)
    }
}

/// Multi-line lexer state preserved across consecutive lines inside a fenced code block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LexerState {
    pub in_block_comment: bool,
}

/// Tokenize one line of `lang` using multi-line `state`.
pub fn tokenize_code_line(
    line: &str,
    lang: CodeLanguage,
    state: &mut LexerState,
) -> Vec<(String, SyntaxTokenKind)> {
    match lang {
        CodeLanguage::Diff => tokenize_diff_line(line),
        CodeLanguage::Json => tokenize_json_line(line),
        CodeLanguage::Toml => tokenize_toml_line(line),
        CodeLanguage::Yaml => tokenize_yaml_line(line),
        _ => tokenize_imperative_line(line, lang, state),
    }
}

fn tokenize_diff_line(line: &str) -> Vec<(String, SyntaxTokenKind)> {
    let kind = if line.starts_with("diff ")
        || line.starts_with("index ")
        || line.starts_with("--- ")
        || line.starts_with("+++ ")
        || line.starts_with("new file")
        || line.starts_with("deleted file")
    {
        SyntaxTokenKind::DiffHeader
    } else if line.starts_with("@@") {
        SyntaxTokenKind::DiffHunk
    } else if line.starts_with('+') {
        SyntaxTokenKind::DiffAdd
    } else if line.starts_with('-') {
        SyntaxTokenKind::DiffDel
    } else if line.starts_with('\\') {
        SyntaxTokenKind::Comment
    } else {
        SyntaxTokenKind::Plain
    };
    vec![(line.to_owned(), kind)]
}

fn tokenize_json_line(line: &str) -> Vec<(String, SyntaxTokenKind)> {
    let chars: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut idx = 0usize;
    while let Some(&ch) = chars.get(idx) {
        if ch == '/' && chars.get(idx + 1) == Some(&'/') {
            out.push((
                chars.get(idx..).unwrap_or(&[]).iter().collect(),
                SyntaxTokenKind::Comment,
            ));
            break;
        }
        if ch == '"' {
            let (lit, next_idx) = scan_quoted(&chars, idx, '"');
            let is_key = chars
                .get(next_idx..)
                .and_then(|rest| rest.iter().find(|cand| !cand.is_whitespace()))
                == Some(&':');
            out.push((
                lit,
                if is_key {
                    SyntaxTokenKind::Variable
                } else {
                    SyntaxTokenKind::String
                },
            ));
            idx = next_idx;
        } else if ch.is_ascii_digit()
            || (ch == '-' && chars.get(idx + 1).is_some_and(char::is_ascii_digit))
        {
            let (num, next_idx) = scan_number(&chars, idx);
            out.push((num, SyntaxTokenKind::Number));
            idx = next_idx;
        } else if ch.is_ascii_alphabetic() {
            let (ident, next_idx) = scan_ident(&chars, idx);
            let kind = if matches!(ident.as_str(), "true" | "false" | "null") {
                SyntaxTokenKind::Keyword
            } else {
                SyntaxTokenKind::Plain
            };
            out.push((ident, kind));
            idx = next_idx;
        } else {
            out.push((ch.to_string(), SyntaxTokenKind::Plain));
            idx += 1;
        }
    }
    out
}

fn tokenize_toml_line(line: &str) -> Vec<(String, SyntaxTokenKind)> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![(line.to_owned(), SyntaxTokenKind::Comment)];
    }
    if trimmed.starts_with('[') {
        if let Some(hash) = line.find('#') {
            let head = line.get(..hash).unwrap_or(line).to_owned();
            let tail = line.get(hash..).unwrap_or("").to_owned();
            return vec![
                (head, SyntaxTokenKind::Type),
                (tail, SyntaxTokenKind::Comment),
            ];
        }
        return vec![(line.to_owned(), SyntaxTokenKind::Type)];
    }
    if let Some(eq_pos) = line.find('=') {
        let key_part = line.get(..eq_pos).unwrap_or("");
        let rest = line.get(eq_pos + 1..).unwrap_or("");
        let mut out = vec![
            (key_part.to_owned(), SyntaxTokenKind::Variable),
            ("=".to_owned(), SyntaxTokenKind::Plain),
        ];
        let mut state = LexerState::default();
        out.extend(tokenize_imperative_line(
            rest,
            CodeLanguage::Toml,
            &mut state,
        ));
        return out;
    }
    let mut state = LexerState::default();
    tokenize_imperative_line(line, CodeLanguage::Toml, &mut state)
}

fn tokenize_yaml_line(line: &str) -> Vec<(String, SyntaxTokenKind)> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![(line.to_owned(), SyntaxTokenKind::Comment)];
    }
    if let Some(colon_pos) = find_yaml_key_colon(line) {
        let key_part = line.get(..colon_pos).unwrap_or("");
        let rest = line.get(colon_pos + 1..).unwrap_or("");
        let mut out = vec![
            (key_part.to_owned(), SyntaxTokenKind::Variable),
            (":".to_owned(), SyntaxTokenKind::Plain),
        ];
        let mut state = LexerState::default();
        out.extend(tokenize_imperative_line(
            rest,
            CodeLanguage::Yaml,
            &mut state,
        ));
        return out;
    }
    let mut state = LexerState::default();
    tokenize_imperative_line(line, CodeLanguage::Yaml, &mut state)
}

fn find_yaml_key_colon(line: &str) -> Option<usize> {
    let mut in_quote = false;
    for (idx, ch) in line.char_indices() {
        if ch == '"' || ch == '\'' {
            in_quote = !in_quote;
        } else if !in_quote && ch == '#' {
            return None;
        } else if !in_quote && ch == ':' {
            let next = line.get(idx + 1..).and_then(|rest| rest.chars().next());
            if next.is_none_or(char::is_whitespace) {
                return Some(idx);
            }
        }
    }
    None
}

fn tokenize_imperative_line(
    line: &str,
    lang: CodeLanguage,
    state: &mut LexerState,
) -> Vec<(String, SyntaxTokenKind)> {
    let chars: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut idx = 0usize;

    while let Some(&ch) = chars.get(idx) {
        if state.in_block_comment {
            let start = idx;
            while idx < chars.len() {
                if chars.get(idx) == Some(&'*') && chars.get(idx + 1) == Some(&'/') {
                    idx += 2;
                    state.in_block_comment = false;
                    break;
                }
                idx += 1;
            }
            let chunk: String = chars.get(start..idx).unwrap_or(&[]).iter().collect();
            out.push((chunk, SyntaxTokenKind::Comment));
            continue;
        }

        // Line comments
        let starts_slash_comment =
            lang.uses_slash_comments() && ch == '/' && chars.get(idx + 1) == Some(&'/');
        let starts_hash_comment = lang.uses_hash_comments() && ch == '#';
        let starts_sql_comment =
            lang.uses_dash_comments() && ch == '-' && chars.get(idx + 1) == Some(&'-');
        if starts_slash_comment || starts_hash_comment || starts_sql_comment {
            let rest: String = chars.get(idx..).unwrap_or(&[]).iter().collect();
            out.push((rest, SyntaxTokenKind::Comment));
            break;
        }

        // Block comment start `/*`
        if lang.uses_block_comments() && ch == '/' && chars.get(idx + 1) == Some(&'*') {
            state.in_block_comment = true;
            let start = idx;
            idx += 2;
            while idx < chars.len() {
                if chars.get(idx) == Some(&'*') && chars.get(idx + 1) == Some(&'/') {
                    idx += 2;
                    state.in_block_comment = false;
                    break;
                }
                idx += 1;
            }
            let chunk: String = chars.get(start..idx).unwrap_or(&[]).iter().collect();
            out.push((chunk, SyntaxTokenKind::Comment));
            continue;
        }

        // Strings & template literals (avoid treating Rust lifetimes `'a` as char literals!)
        let is_rust_lifetime = lang == CodeLanguage::Rust
            && ch == '\''
            && chars
                .get(idx + 1)
                .is_some_and(|next| next.is_ascii_alphabetic() || *next == '_')
            && chars.get(idx + 2) != Some(&'\'');
        if (ch == '"' || ch == '`' || (ch == '\'' && !is_rust_lifetime))
            && lang != CodeLanguage::Plain
        {
            let (lit, next_idx) = scan_quoted(&chars, idx, ch);
            out.push((lit, SyntaxTokenKind::String));
            idx = next_idx;
            continue;
        }
        if is_rust_lifetime {
            let (ident, next_idx) = scan_ident(&chars, idx + 1);
            out.push((format!("'{ident}"), SyntaxTokenKind::Type));
            idx = next_idx;
            continue;
        }

        // Shell `$VAR` / `${VAR}` variables
        if lang == CodeLanguage::Shell && ch == '$' {
            let mut end = idx + 1;
            if chars.get(end) == Some(&'{') {
                end += 1;
                while let Some(&next) = chars.get(end) {
                    end += 1;
                    if next == '}' {
                        break;
                    }
                }
            } else {
                while chars
                    .get(end)
                    .is_some_and(|next| next.is_ascii_alphanumeric() || *next == '_')
                {
                    end += 1;
                }
            }
            let var: String = chars.get(idx..end).unwrap_or(&[]).iter().collect();
            out.push((var, SyntaxTokenKind::Variable));
            idx = end;
            continue;
        }

        // Numbers
        if ch.is_ascii_digit() {
            let (num, next_idx) = scan_number(&chars, idx);
            out.push((num, SyntaxTokenKind::Number));
            idx = next_idx;
            continue;
        }

        // Identifiers (keywords, types, functions/macros, variables)
        if ch.is_ascii_alphabetic() || ch == '_' {
            let (ident, next_idx) = scan_ident(&chars, idx);
            let next_non_ws = chars
                .get(next_idx..)
                .and_then(|rest| rest.iter().find(|cand| !cand.is_whitespace()))
                .copied();
            let is_rust_macro = lang == CodeLanguage::Rust && chars.get(next_idx) == Some(&'!');
            let kind = classify_identifier(&ident, lang, next_non_ws, is_rust_macro);
            if is_rust_macro {
                out.push((format!("{ident}!"), SyntaxTokenKind::Function));
                idx = next_idx + 1;
            } else {
                out.push((ident, kind));
                idx = next_idx;
            }
            continue;
        }

        // Punctuation / whitespace run
        let start = idx;
        idx += 1;
        while let Some(&next) = chars.get(idx) {
            let breaks = next.is_ascii_alphanumeric()
                || next == '_'
                || matches!(next, '"' | '\'' | '`' | '/' | '#' | '$' | '-');
            if breaks {
                break;
            }
            idx += 1;
        }
        let punct: String = chars.get(start..idx).unwrap_or(&[]).iter().collect();
        out.push((punct, SyntaxTokenKind::Plain));
    }

    out
}

fn scan_quoted(chars: &[char], start: usize, quote: char) -> (String, usize) {
    let mut lit = String::from(quote);
    let mut idx = start + 1;
    while let Some(&next) = chars.get(idx) {
        lit.push(next);
        idx += 1;
        if next == '\\' {
            if let Some(&escaped) = chars.get(idx) {
                lit.push(escaped);
                idx += 1;
            }
            continue;
        }
        if next == quote {
            break;
        }
    }
    (lit, idx)
}

fn scan_ident(chars: &[char], start: usize) -> (String, usize) {
    let mut ident = String::new();
    let mut idx = start;
    while let Some(&next) = chars
        .get(idx)
        .filter(|cand| cand.is_ascii_alphanumeric() || **cand == '_')
    {
        ident.push(next);
        idx += 1;
    }
    (ident, idx)
}

fn scan_number(chars: &[char], start: usize) -> (String, usize) {
    let mut num = String::new();
    let mut idx = start;
    if chars.get(idx) == Some(&'-') {
        num.push('-');
        idx += 1;
    }
    while let Some(&next) = chars.get(idx) {
        let valid = next.is_ascii_hexdigit()
            || matches!(
                next,
                '_' | '.' | 'x' | 'X' | 'b' | 'B' | 'o' | 'O' | 'e' | 'E' | 'u' | 'i' | 'f'
            );
        if !valid {
            break;
        }
        num.push(next);
        idx += 1;
    }
    (num, idx)
}

fn classify_identifier(
    ident: &str,
    lang: CodeLanguage,
    next_non_ws: Option<char>,
    is_rust_macro: bool,
) -> SyntaxTokenKind {
    if is_rust_macro {
        return SyntaxTokenKind::Function;
    }
    if is_keyword(ident, lang) {
        return SyntaxTokenKind::Keyword;
    }
    if is_builtin_type(ident, lang) {
        return SyntaxTokenKind::Type;
    }
    if next_non_ws == Some('(') {
        return SyntaxTokenKind::Function;
    }
    if ident.chars().next().is_some_and(char::is_uppercase) && ident.chars().any(char::is_lowercase)
    {
        return SyntaxTokenKind::Type;
    }
    SyntaxTokenKind::Variable
}

fn is_keyword(ident: &str, lang: CodeLanguage) -> bool {
    if lang == CodeLanguage::Sql {
        let upper = ident.to_ascii_uppercase();
        return matches!(
            upper.as_str(),
            "SELECT"
                | "FROM"
                | "WHERE"
                | "INSERT"
                | "INTO"
                | "VALUES"
                | "UPDATE"
                | "SET"
                | "DELETE"
                | "CREATE"
                | "TABLE"
                | "INDEX"
                | "DROP"
                | "ALTER"
                | "JOIN"
                | "LEFT"
                | "RIGHT"
                | "INNER"
                | "OUTER"
                | "ON"
                | "AND"
                | "OR"
                | "NOT"
                | "NULL"
                | "AS"
                | "IN"
                | "IS"
                | "ORDER"
                | "BY"
                | "GROUP"
                | "HAVING"
                | "LIMIT"
                | "OFFSET"
                | "DISTINCT"
                | "UNION"
                | "WITH"
                | "PRIMARY"
                | "KEY"
                | "TRUE"
                | "FALSE"
        );
    }
    match lang {
        CodeLanguage::Rust => matches!(
            ident,
            "as" | "async"
                | "await"
                | "break"
                | "const"
                | "continue"
                | "crate"
                | "dyn"
                | "else"
                | "enum"
                | "extern"
                | "false"
                | "fn"
                | "for"
                | "if"
                | "impl"
                | "in"
                | "let"
                | "loop"
                | "match"
                | "mod"
                | "move"
                | "mut"
                | "pub"
                | "ref"
                | "return"
                | "self"
                | "static"
                | "struct"
                | "super"
                | "trait"
                | "true"
                | "type"
                | "unsafe"
                | "use"
                | "where"
                | "while"
        ),
        CodeLanguage::TypeScript | CodeLanguage::JavaScript => matches!(
            ident,
            "as" | "async"
                | "await"
                | "break"
                | "case"
                | "catch"
                | "class"
                | "const"
                | "continue"
                | "default"
                | "delete"
                | "do"
                | "else"
                | "enum"
                | "export"
                | "extends"
                | "false"
                | "finally"
                | "for"
                | "from"
                | "function"
                | "if"
                | "implements"
                | "import"
                | "in"
                | "instanceof"
                | "interface"
                | "let"
                | "new"
                | "null"
                | "of"
                | "private"
                | "protected"
                | "public"
                | "readonly"
                | "return"
                | "static"
                | "super"
                | "switch"
                | "this"
                | "throw"
                | "true"
                | "try"
                | "type"
                | "typeof"
                | "undefined"
                | "var"
                | "void"
                | "while"
                | "yield"
        ),
        CodeLanguage::Python => matches!(
            ident,
            "False"
                | "None"
                | "True"
                | "and"
                | "as"
                | "assert"
                | "async"
                | "await"
                | "break"
                | "class"
                | "continue"
                | "def"
                | "del"
                | "elif"
                | "else"
                | "except"
                | "finally"
                | "for"
                | "from"
                | "global"
                | "if"
                | "import"
                | "in"
                | "is"
                | "lambda"
                | "nonlocal"
                | "not"
                | "or"
                | "pass"
                | "raise"
                | "return"
                | "try"
                | "while"
                | "with"
                | "yield"
        ),
        CodeLanguage::Go => matches!(
            ident,
            "break"
                | "case"
                | "chan"
                | "const"
                | "continue"
                | "default"
                | "defer"
                | "else"
                | "fallthrough"
                | "false"
                | "for"
                | "func"
                | "go"
                | "goto"
                | "if"
                | "import"
                | "interface"
                | "map"
                | "nil"
                | "package"
                | "range"
                | "return"
                | "select"
                | "struct"
                | "switch"
                | "true"
                | "type"
                | "var"
        ),
        CodeLanguage::Shell => matches!(
            ident,
            "if" | "then"
                | "else"
                | "elif"
                | "fi"
                | "for"
                | "in"
                | "do"
                | "done"
                | "while"
                | "until"
                | "case"
                | "esac"
                | "function"
                | "local"
                | "export"
                | "return"
                | "exit"
                | "set"
                | "true"
                | "false"
        ),
        CodeLanguage::Toml | CodeLanguage::Yaml | CodeLanguage::Json => {
            matches!(ident, "true" | "false" | "null" | "yes" | "no")
        }
        CodeLanguage::Sql | CodeLanguage::Diff | CodeLanguage::Plain => false,
    }
}

fn is_builtin_type(ident: &str, lang: CodeLanguage) -> bool {
    match lang {
        CodeLanguage::Rust => matches!(
            ident,
            "bool"
                | "char"
                | "str"
                | "u8"
                | "u16"
                | "u32"
                | "u64"
                | "u128"
                | "usize"
                | "i8"
                | "i16"
                | "i32"
                | "i64"
                | "i128"
                | "isize"
                | "f32"
                | "f64"
                | "Self"
                | "Option"
                | "Result"
                | "Vec"
                | "String"
                | "Box"
                | "Arc"
        ),
        CodeLanguage::TypeScript | CodeLanguage::JavaScript => matches!(
            ident,
            "string"
                | "number"
                | "boolean"
                | "bigint"
                | "symbol"
                | "unknown"
                | "never"
                | "any"
                | "object"
                | "Promise"
                | "Array"
                | "Record"
                | "Map"
                | "Set"
        ),
        CodeLanguage::Python => matches!(
            ident,
            "int" | "float" | "str" | "bool" | "bytes" | "list" | "dict" | "set" | "tuple"
        ),
        CodeLanguage::Go => matches!(
            ident,
            "bool"
                | "string"
                | "int"
                | "int8"
                | "int16"
                | "int32"
                | "int64"
                | "uint"
                | "uint8"
                | "uint16"
                | "uint32"
                | "uint64"
                | "uintptr"
                | "byte"
                | "rune"
                | "float32"
                | "float64"
                | "error"
                | "any"
        ),
        CodeLanguage::Sql => {
            let upper = ident.to_ascii_uppercase();
            matches!(
                upper.as_str(),
                "INT"
                    | "INTEGER"
                    | "BIGINT"
                    | "TEXT"
                    | "VARCHAR"
                    | "BOOLEAN"
                    | "TIMESTAMP"
                    | "UUID"
            )
        }
        _ => false,
    }
}
