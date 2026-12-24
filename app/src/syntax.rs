//! Lightweight zero-dependency syntax highlighter for Syllabary code blocks.

/// Supported syntax highlighting languages stored compactly in `ParaFmt::code_lang`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum CodeLang {
    #[default]
    Plain = 0,
    Rust = 1,
    Python = 2,
    C = 3,
    JavaScript = 4,
    Html = 5,
    Json = 6,
    Sql = 7,
    Bash = 8,
    PowerShell = 9,
}

impl CodeLang {
    pub const ALL: &'static [Self] = &[
        Self::Plain,
        Self::Rust,
        Self::Python,
        Self::C,
        Self::JavaScript,
        Self::Html,
        Self::Json,
        Self::Sql,
        Self::Bash,
        Self::PowerShell,
    ];

    pub fn from_id(id: u8) -> Self {
        match id {
            1 => Self::Rust,
            2 => Self::Python,
            3 => Self::C,
            4 => Self::JavaScript,
            5 => Self::Html,
            6 => Self::Json,
            7 => Self::Sql,
            8 => Self::Bash,
            9 => Self::PowerShell,
            _ => Self::Plain,
        }
    }

    pub fn from_fence(info: &str) -> Self {
        let token = info.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
        match token.as_str() {
            "rs" | "rust" => Self::Rust,
            "py" | "python" => Self::Python,
            "c" | "h" | "cpp" | "c++" | "cxx" | "hpp" => Self::C,
            "js" | "jsx" | "ts" | "tsx" | "javascript" | "typescript" => Self::JavaScript,
            "html" | "htm" | "xml" | "svg" => Self::Html,
            "json" | "jsonc" => Self::Json,
            "sql" => Self::Sql,
            "sh" | "bash" | "zsh" | "shell" => Self::Bash,
            "ps1" | "pwsh" | "powershell" => Self::PowerShell,
            _ => Self::Plain,
        }
    }

    pub fn fence_name(self) -> &'static str {
        match self {
            Self::Plain => "",
            Self::Rust => "rust",
            Self::Python => "python",
            Self::C => "c",
            Self::JavaScript => "javascript",
            Self::Html => "html",
            Self::Json => "json",
            Self::Sql => "sql",
            Self::Bash => "bash",
            Self::PowerShell => "powershell",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Plain => "Plain",
            Self::Rust => "Rust",
            Self::Python => "Python",
            Self::C => "C / C++",
            Self::JavaScript => "JS / TS",
            Self::Html => "HTML / XML",
            Self::Json => "JSON",
            Self::Sql => "SQL",
            Self::Bash => "Bash",
            Self::PowerShell => "PowerShell",
        }
    }

    pub fn next(self) -> Self {
        let idx = (self as usize + 1) % Self::ALL.len();
        Self::ALL[idx]
    }
}

const COL_DEFAULT: [u8; 3] = [36, 41, 47];
const COL_KEYWORD: [u8; 3] = [149, 56, 178];
const COL_STRING: [u8; 3] = [17, 99, 41];
const COL_COMMENT: [u8; 3] = [110, 119, 129];
const COL_NUMBER: [u8; 3] = [179, 89, 0];
const COL_TYPE: [u8; 3] = [5, 80, 174];

fn is_keyword(lang: CodeLang, word: &str) -> bool {
    match lang {
        CodeLang::Rust => matches!(
            word,
            "fn" | "let" | "mut" | "pub" | "struct" | "enum" | "impl" | "trait" | "for" | "in"
                | "while" | "loop" | "if" | "else" | "match" | "return" | "use" | "mod" | "const"
                | "static" | "where" | "async" | "await" | "move" | "ref" | "self" | "Self"
                | "true" | "false" | "as" | "crate" | "super" | "type" | "unsafe"
        ),
        CodeLang::Python => matches!(
            word,
            "def" | "class" | "if" | "elif" | "else" | "for" | "in" | "while" | "return"
                | "import" | "from" | "as" | "with" | "try" | "except" | "finally" | "raise"
                | "pass" | "break" | "continue" | "lambda" | "yield" | "async" | "await"
                | "True" | "False" | "None" | "and" | "or" | "not" | "is"
        ),
        CodeLang::C => matches!(
            word,
            "int" | "char" | "void" | "float" | "double" | "long" | "short" | "unsigned"
                | "signed" | "struct" | "enum" | "union" | "typedef" | "const" | "static"
                | "extern" | "return" | "if" | "else" | "for" | "while" | "do" | "switch"
                | "case" | "default" | "break" | "continue" | "sizeof" | "class" | "namespace"
                | "auto" | "template" | "public" | "private" | "virtual" | "true" | "false" | "nullptr"
        ),
        CodeLang::JavaScript => matches!(
            word,
            "function" | "const" | "let" | "var" | "if" | "else" | "for" | "while" | "return"
                | "class" | "extends" | "new" | "import" | "export" | "from" | "default"
                | "async" | "await" | "try" | "catch" | "finally" | "throw" | "switch" | "case"
                | "true" | "false" | "null" | "undefined" | "interface" | "type"
        ),
        CodeLang::Json => matches!(word, "true" | "false" | "null"),
        CodeLang::Sql => {
            let up = word.to_ascii_uppercase();
            matches!(
                up.as_str(),
                "SELECT" | "FROM" | "WHERE" | "INSERT" | "INTO" | "VALUES" | "UPDATE" | "SET"
                    | "DELETE" | "CREATE" | "TABLE" | "DROP" | "ALTER" | "JOIN" | "LEFT" | "RIGHT"
                    | "INNER" | "ON" | "GROUP" | "BY" | "ORDER" | "LIMIT" | "AND" | "OR" | "NOT"
                    | "AS" | "NULL" | "DISTINCT" | "COUNT" | "SUM"
            )
        }
        CodeLang::Bash => matches!(
            word,
            "if" | "then" | "else" | "elif" | "fi" | "for" | "do" | "done" | "while" | "case"
                | "esac" | "in" | "function" | "local" | "export" | "echo" | "exit" | "return"
        ),
        CodeLang::PowerShell => {
            let lo = word.to_ascii_lowercase();
            matches!(
                lo.as_str(),
                "function" | "param" | "if" | "elseif" | "else" | "foreach" | "for" | "while"
                    | "switch" | "return" | "try" | "catch" | "finally" | "throw" | "true" | "false"
            )
        }
        CodeLang::Html | CodeLang::Plain => false,
    }
}

/// Computes per-character RGB highlight colors for a single line of code.
pub fn highlight_line(lang: CodeLang, text: &[char]) -> Vec<[u8; 3]> {
    let n = text.len();
    let mut cols = vec![COL_DEFAULT; n];
    if lang == CodeLang::Plain || n == 0 {
        return cols;
    }

    let line_comment_slash = matches!(lang, CodeLang::Rust | CodeLang::C | CodeLang::JavaScript);
    let line_comment_hash = matches!(lang, CodeLang::Python | CodeLang::Bash | CodeLang::PowerShell);
    let line_comment_dash = lang == CodeLang::Sql;

    let mut i = 0;
    while i < n {
        let ch = text[i];
        // Line comments
        if (line_comment_slash && ch == '/' && text.get(i + 1) == Some(&'/'))
            || (line_comment_hash && ch == '#')
            || (line_comment_dash && ch == '-' && text.get(i + 1) == Some(&'-'))
        {
            for c in &mut cols[i..n] {
                *c = COL_COMMENT;
            }
            break;
        }
        // HTML tags
        if lang == CodeLang::Html && ch == '<' {
            let start = i;
            i += 1;
            while i < n && text[i] != '>' {
                i += 1;
            }
            if i < n {
                i += 1;
            }
            for c in &mut cols[start..i] {
                *c = COL_TYPE;
            }
            continue;
        }
        // String literals
        if ch == '"' || ch == '\'' || (lang == CodeLang::JavaScript && ch == '`') {
            let quote = ch;
            let start = i;
            i += 1;
            while i < n {
                if text[i] == '\\' && i + 1 < n {
                    i += 2;
                    continue;
                }
                let cur = text[i];
                i += 1;
                if cur == quote {
                    break;
                }
            }
            for c in &mut cols[start..i] {
                *c = COL_STRING;
            }
            continue;
        }
        // Numbers
        if ch.is_ascii_digit() {
            let start = i;
            while i < n && (text[i].is_ascii_alphanumeric() || text[i] == '.' || text[i] == '_') {
                i += 1;
            }
            for c in &mut cols[start..i] {
                *c = COL_NUMBER;
            }
            continue;
        }
        // Identifiers / keywords / types
        if ch.is_ascii_alphabetic() || ch == '_' || (lang == CodeLang::PowerShell && ch == '$') {
            let start = i;
            i += 1;
            while i < n && (text[i].is_ascii_alphanumeric() || text[i] == '_' || text[i] == '-') {
                if text[i] == '-' && lang != CodeLang::PowerShell {
                    break;
                }
                i += 1;
            }
            let word: String = text[start..i].iter().collect();
            let color = if lang == CodeLang::PowerShell && word.starts_with('$') {
                COL_TYPE
            } else if is_keyword(lang, &word) {
                COL_KEYWORD
            } else if word.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                && matches!(lang, CodeLang::Rust | CodeLang::Python | CodeLang::JavaScript | CodeLang::C)
            {
                COL_TYPE
            } else {
                COL_DEFAULT
            };
            for c in &mut cols[start..i] {
                *c = color;
            }
            continue;
        }
        i += 1;
    }
    cols
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntax_highlights_rust_python_and_json_tokens() {
        let rust_line: Vec<char> = "fn main() { let x = 42; // hi".chars().collect();
        let rc = highlight_line(CodeLang::Rust, &rust_line);
        assert_eq!(rc[0], COL_KEYWORD); // fn
        assert_eq!(rc[20], COL_NUMBER); // 42
        assert_eq!(rc[rust_line.len() - 1], COL_COMMENT); // // hi

        let py_line: Vec<char> = "def greet(): return \"hello\"".chars().collect();
        let pc = highlight_line(CodeLang::Python, &py_line);
        assert_eq!(pc[0], COL_KEYWORD); // def
        assert_eq!(pc[py_line.len() - 2], COL_STRING); // "hello"

        assert_eq!(CodeLang::from_fence("rs"), CodeLang::Rust);
        assert_eq!(CodeLang::from_fence("powershell"), CodeLang::PowerShell);
    }
}
