use crate::token::*;
use std::fmt;

/// Source tokenizations this process has run, for the analysis-count
/// instrument (`harn_parser::analysis::process_stats`).
static TOKENIZE_RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How many times this process has tokenized a source.
pub fn process_tokenize_runs() -> usize {
    TOKENIZE_RUNS.load(std::sync::atomic::Ordering::Relaxed)
}

mod positioned;

/// Lexer errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LexerError {
    UnexpectedCharacter(char, Span),
    UnterminatedString(Span),
    UnterminatedBlockComment(Span),
    /// A number literal its type cannot hold: an integer outside `i64` or an infinite float.
    NumberLiteralOutOfRange(String, Span),
}

impl LexerError {
    /// The source span the error points at.
    #[must_use]
    pub fn span(&self) -> Span {
        match self {
            LexerError::UnexpectedCharacter(_, span)
            | LexerError::UnterminatedString(span)
            | LexerError::UnterminatedBlockComment(span)
            | LexerError::NumberLiteralOutOfRange(_, span) => *span,
        }
    }
}

impl fmt::Display for LexerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LexerError::UnexpectedCharacter(ch, span) => {
                write!(f, "Unexpected character '{ch}' at {span}")
            }
            LexerError::UnterminatedString(span) => {
                write!(f, "Unterminated string at {span}")
            }
            LexerError::UnterminatedBlockComment(span) => {
                write!(f, "Unterminated block comment at {span}")
            }
            LexerError::NumberLiteralOutOfRange(lit, span) => {
                write!(
                    f,
                    "Number literal `{lit}` is out of range for {} at {span}",
                    number_literal_type(lit)
                )
            }
        }
    }
}

impl std::error::Error for LexerError {}

/// The type a number literal names: a fraction or an exponent makes a float.
pub fn number_literal_type(literal: &str) -> &'static str {
    if literal.contains(['.', 'e', 'E']) {
        "float (f64)"
    } else {
        "int (i64)"
    }
}

/// Byte-indexed scanner producing tokens.
///
/// The lexer borrows the source text and walks it as UTF-8 bytes: every piece
/// of Harn syntax (operators, quotes, digits, keywords) is ASCII, so the hot
/// dispatch loop matches single bytes, and token text is carved out of the
/// source with one slice per token instead of accumulating `char`s one push at
/// a time. Non-ASCII input only ever appears inside identifiers, strings, and
/// comments; those paths decode a full `char` exactly where Unicode semantics
/// matter (identifier alphabet checks, column counting, error reporting).
/// UTF-8 continuation bytes never collide with ASCII byte comparisons, so byte
/// dispatch is safe without decoding first.
///
/// Columns count Unicode scalar values (not bytes), matching every span
/// consumer (`harn fmt`, the LSP, diagnostics); byte offsets in spans address
/// the owning file directly.
pub struct Lexer<'src> {
    src: &'src str,
    /// Byte index of the scan position within `src`.
    pos: usize,
    /// Byte offset of `src[0]` within the owning file (non-zero when re-lexing
    /// a slice, e.g. an interpolation hole).
    base: usize,
    line: usize,
    column: usize,
}

impl<'src> Lexer<'src> {
    pub fn new(source: &'src str) -> Self {
        Self {
            src: source,
            pos: 0,
            base: 0,
            line: 1,
            column: 1,
        }
    }

    /// Tokenize source code, including comment tokens.
    pub fn tokenize_with_comments(&mut self) -> Result<Vec<Token>, LexerError> {
        self.tokenize_inner(true)
    }

    pub fn tokenize(&mut self) -> Result<Vec<Token>, LexerError> {
        self.tokenize_inner(false)
    }

    fn tokenize_inner(&mut self, keep_comments: bool) -> Result<Vec<Token>, LexerError> {
        TOKENIZE_RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // Harn source averages roughly six bytes per token; reserving that up
        // front spares the token vector its doubling copies (tokens are large
        // — a `TokenKind` plus a five-word `Span`), at the cost of one bounded
        // over-allocation on comment- or string-heavy files.
        let mut tokens = Vec::with_capacity(self.src.len() / 6 + 8);
        let bytes = self.src.as_bytes();

        // Skip a `#!` shebang line if present at the very start of the file.
        // Only valid at byte offset 0 — anywhere else, `#` is still an error.
        if self.pos == 0 && bytes.starts_with(b"#!") {
            let text = self.rest_of_line();
            self.consume_str(text);
        }

        while let Some(byte) = self.byte_at(self.pos) {
            match byte {
                b' ' | b'\t' | b'\r' => {
                    // Consume the whole run (indentation comes in blocks) in a
                    // tight loop instead of one trip through this match per
                    // byte.
                    let run = bytes[self.pos..]
                        .iter()
                        .position(|&b| !matches!(b, b' ' | b'\t' | b'\r'))
                        .unwrap_or(bytes.len() - self.pos);
                    self.pos += run;
                    self.column += run;
                    continue;
                }
                // Join LF or CRLF continuations; formatter output must parse
                // on Windows checkouts.
                b'\\'
                    if self.byte_at(self.pos + 1) == Some(b'\n')
                        || (self.byte_at(self.pos + 1) == Some(b'\r')
                            && self.byte_at(self.pos + 2) == Some(b'\n')) =>
                {
                    self.pos += if self.byte_at(self.pos + 1) == Some(b'\r') {
                        3
                    } else {
                        2
                    };
                    self.line += 1;
                    self.column = 1;
                    continue;
                }
                b'\n' => {
                    let start = self.byte_pos();
                    tokens.push(Token::with_span(
                        TokenKind::Newline,
                        Span::with_offsets(start, start + 1, self.line, self.column),
                    ));
                    self.pos += 1;
                    self.line += 1;
                    self.column = 1;
                    continue;
                }
                b'/' if self.byte_at(self.pos + 1) == Some(b'/') => {
                    tokens.extend(self.read_line_comment(keep_comments));
                    continue;
                }
                b'/' if self.byte_at(self.pos + 1) == Some(b'*') => {
                    tokens.extend(self.read_block_comment(keep_comments)?);
                    continue;
                }
                b'r' if self.byte_at(self.pos + 1) == Some(b'"') => {
                    tokens.push(self.read_raw_string()?);
                    continue;
                }
                // Hashed raw string: r#"..."#, r##"..."##, etc. The `#` run
                // lets the body hold literal `"` without escaping — the close
                // is the first `"` followed by the matching number of `#`.
                // Only treated as a raw string when the `#` run is actually
                // followed by `"`; otherwise we fall through (no
                // `r#`-identifier syntax in Harn).
                b'r' if self.byte_at(self.pos + 1) == Some(b'#') => {
                    if let Some(hashes) = self.raw_hash_count() {
                        tokens.push(self.read_raw_string_hashed(hashes)?);
                        continue;
                    }
                    tokens.push(self.read_identifier());
                    continue;
                }
                b'"' => {
                    tokens.push(self.read_string()?);
                    continue;
                }
                b'0'..=b'9' => {
                    tokens.push(self.read_number()?);
                    continue;
                }
                b'A'..=b'Z' | b'a'..=b'z' | b'_' => {
                    tokens.push(self.read_identifier());
                    continue;
                }
                _ => {}
            }

            // Non-ASCII bytes reach here: a Unicode-alphabetic char starts an
            // identifier, anything else is the same error the ASCII fallthrough
            // reports below.
            if byte >= 0x80 {
                let ch = self.char_at(self.pos).expect("pos is a char boundary");
                if ch.is_alphabetic() {
                    tokens.push(self.read_identifier());
                    continue;
                }
                return Err(self.unexpected_character(ch));
            }

            if let Some(tok) = self.try_range_op() {
                tokens.push(tok);
                continue;
            }

            if let Some(tok) = self.try_two_char_op() {
                tokens.push(tok);
                continue;
            }

            if let Some(kind) = Self::single_char_token(byte) {
                let start = self.byte_pos();
                let col = self.column;
                self.pos += 1;
                self.column += 1;
                tokens.push(Token::with_span(
                    kind,
                    Span::with_offsets(start, self.byte_pos(), self.line, col),
                ));
                continue;
            }

            return Err(self.unexpected_character(byte as char));
        }

        tokens.push(Token::with_span(
            TokenKind::Eof,
            Span::with_offsets(self.byte_pos(), self.byte_pos(), self.line, self.column),
        ));
        Ok(tokens)
    }

    /// Absolute byte offset of the scan position within the owning file.
    #[inline]
    fn byte_pos(&self) -> usize {
        self.base + self.pos
    }

    /// Slice of the source between two recorded scan positions.
    ///
    /// Every recorded position is a char boundary by construction: the
    /// scanner only advances by whole ASCII bytes or by `char::len_utf8`
    /// of a decoded char, so slicing between two of them cannot split a
    /// UTF-8 sequence.
    #[inline]
    #[expect(
        clippy::string_slice,
        reason = "scan positions only ever advance by whole chars, so they are char boundaries"
    )]
    fn src_slice(&self, start: usize, end: usize) -> &'src str {
        &self.src[start..end]
    }

    /// Source suffix starting at a recorded scan position (see
    /// [`Lexer::src_slice`] for the boundary argument).
    #[inline]
    #[expect(
        clippy::string_slice,
        reason = "scan positions only ever advance by whole chars, so they are char boundaries"
    )]
    fn src_from(&self, start: usize) -> &'src str {
        &self.src[start..]
    }

    #[inline]
    fn byte_at(&self, index: usize) -> Option<u8> {
        self.src.as_bytes().get(index).copied()
    }

    /// Decode the char starting at byte `index` (must be a char boundary).
    #[inline]
    fn char_at(&self, index: usize) -> Option<char> {
        self.src_from(index).chars().next()
    }

    /// The source text from the scan position to (excluding) the next `\n`.
    #[inline]
    fn rest_of_line(&self) -> &'src str {
        let rest = self.src_from(self.pos);
        match rest.as_bytes().iter().position(|&b| b == b'\n') {
            // A byte index left of `\n` in valid UTF-8 is a char boundary.
            #[expect(
                clippy::string_slice,
                reason = "the byte before an ASCII newline is a char boundary in valid UTF-8"
            )]
            Some(len) => &rest[..len],
            None => rest,
        }
    }

    /// Advance past `text` (which must be the source at the scan position),
    /// bumping the column once per char. Must not contain newlines.
    #[inline]
    fn consume_str(&mut self, text: &str) {
        self.pos += text.len();
        self.column += char_count(text);
    }

    /// Advance over one char, bumping the column once. Returns the char.
    #[inline]
    fn bump_char(&mut self) -> Option<char> {
        let ch = self.char_at(self.pos)?;
        self.pos += ch.len_utf8();
        self.column += 1;
        Some(ch)
    }

    fn unexpected_character(&self, ch: char) -> LexerError {
        LexerError::UnexpectedCharacter(
            ch,
            Span::with_offsets(
                self.byte_pos(),
                self.byte_pos() + ch.len_utf8(),
                self.line,
                self.column,
            ),
        )
    }

    fn read_line_comment(&mut self, keep: bool) -> Option<Token> {
        let start_byte = self.byte_pos();
        let start_col = self.column;
        let start_line = self.line;
        self.pos += 2; // `//`
        self.column += 2;
        // `///foo` is a doc comment, but `////foo` (a separator bar) is not.
        let is_doc =
            self.byte_at(self.pos) == Some(b'/') && self.byte_at(self.pos + 1) != Some(b'/');
        if is_doc {
            self.pos += 1;
            self.column += 1;
        }
        let text = self.rest_of_line();
        self.consume_str(text);
        keep.then(|| {
            Token::with_span(
                TokenKind::LineComment {
                    text: text.to_string(),
                    is_doc,
                },
                Span::with_offsets(start_byte, self.byte_pos(), start_line, start_col),
            )
        })
    }

    fn read_block_comment(&mut self, keep: bool) -> Result<Option<Token>, LexerError> {
        let start_byte = self.byte_pos();
        let start = Span::with_offsets(start_byte, start_byte, self.line, self.column);
        self.pos += 2; // `/*`
        self.column += 2;
        // `/** ... */` is a doc comment, but `/*** */` and `/**/` are not.
        let is_doc = self.byte_at(self.pos) == Some(b'*')
            && self.byte_at(self.pos + 1) != Some(b'*')
            && self.byte_at(self.pos + 1) != Some(b'/');
        if is_doc {
            self.pos += 1;
            self.column += 1;
        }
        // The comment text is the contiguous source between the (optional doc
        // marker after the) opening delimiter and the closing `*/` — nested
        // delimiters stay in the text — so it can be sliced instead of built.
        let text_start = self.pos;
        let mut text_end = None;
        let mut depth = 1u32;
        while let Some(byte) = self.byte_at(self.pos) {
            match byte {
                b'/' if self.byte_at(self.pos + 1) == Some(b'*') => {
                    depth += 1;
                    self.pos += 2;
                    self.column += 2;
                }
                b'*' if self.byte_at(self.pos + 1) == Some(b'/') => {
                    depth -= 1;
                    if depth == 0 {
                        text_end = Some(self.pos);
                    }
                    self.pos += 2;
                    self.column += 2;
                    if depth == 0 {
                        break;
                    }
                }
                b'\n' => {
                    self.pos += 1;
                    self.line += 1;
                    self.column = 1;
                }
                _ => {
                    self.bump_char();
                }
            }
        }
        let Some(text_end) = text_end else {
            return Err(LexerError::UnterminatedBlockComment(start));
        };
        // The span must point at the opening `/*` (line/column of `start`),
        // with `end_line` at the closing `*/` — mirroring how multi-line
        // strings record their span. Using `self.line` for the start line
        // here would report the comment's *end* line, which misplaces
        // multi-line block comments for every span consumer (`harn fmt`,
        // the LSP, diagnostics).
        let mut span = Span::with_offsets(start_byte, self.byte_pos(), start.line, start.column);
        span.end_line = self.line;
        Ok(keep.then(|| {
            Token::with_span(
                TokenKind::BlockComment {
                    text: self.src_slice(text_start, text_end).to_string(),
                    is_doc,
                },
                span,
            )
        }))
    }

    /// Capture the raw source text of an interpolation hole `${ ... }`.
    ///
    /// Precondition: the lexer is positioned on the `$` of `${`. This consumes
    /// the opening `${`, the hole's expression text, and the matching closing
    /// `}`, returning the captured expression along with the line/column where
    /// it began (used to anchor diagnostics when the hole is re-lexed).
    ///
    /// The scan is string-literal aware: a `}` or `{` that appears inside a
    /// nested `"..."` string literal does not change brace depth, and a `\`
    /// inside such a literal escapes the next character (so `\"` does not close
    /// the nested string). This lets a hole contain string literals with braces
    /// or quotes, e.g. `${ items["a}b"] }` or `${ x ?? "default" }`, instead of
    /// terminating early at the first inner `}`.
    fn capture_interpolation_expr(
        &mut self,
        start: Span,
    ) -> Result<(String, usize, usize), LexerError> {
        self.pos += 2; // `${`
        self.column += 2;
        let expr_line = self.line;
        let expr_col = self.column;
        let expr_start = self.pos;
        let mut depth = 1usize;
        let mut in_string = false;
        loop {
            let Some(byte) = self.byte_at(self.pos) else {
                return Err(LexerError::UnterminatedString(start));
            };
            if in_string {
                match byte {
                    b'\\' => {
                        // Skip the backslash and the escaped char verbatim; an
                        // escaped quote must not close the nested string
                        // literal.
                        self.pos += 1;
                        self.column += 1;
                        match self.bump_char() {
                            Some('\n') => {
                                self.line += 1;
                                self.column = 1;
                            }
                            Some(_) => {}
                            None => return Err(LexerError::UnterminatedString(start)),
                        }
                        continue;
                    }
                    b'"' => in_string = false,
                    _ => {}
                }
            } else {
                match byte {
                    // A backslash is never valid in expression position. The
                    // usual cause is escaping the quotes of a nested string
                    // literal (`${x ?? \"y\"}`); inside an interpolation hole,
                    // string literals use bare double quotes (`${x ?? "y"}`).
                    // Report it precisely here rather than scanning to EOF and
                    // surfacing a misleading "unterminated string".
                    b'\\' => {
                        return Err(LexerError::UnexpectedCharacter(
                            '\\',
                            Span::with_offsets(
                                self.byte_pos(),
                                self.byte_pos() + 1,
                                self.line,
                                self.column,
                            ),
                        ));
                    }
                    b'"' => in_string = true,
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            if byte == b'\n' {
                self.pos += 1;
                self.line += 1;
                self.column = 1;
            } else {
                self.bump_char();
            }
        }
        let expr = self.src_slice(expr_start, self.pos);
        if expr.trim().is_empty() {
            return Err(LexerError::UnexpectedCharacter(
                '}',
                Span::with_offsets(self.byte_pos(), self.byte_pos() + 1, self.line, self.column),
            ));
        }
        self.pos += 1; // closing `}`
        self.column += 1;
        Ok((expr.to_string(), expr_line, expr_col))
    }

    /// Append the run of ordinary content bytes starting at the scan position
    /// to `value` in one `push_str`, stopping before any byte in `stop` (or a
    /// backslash / newline, which every string form treats specially). Returns
    /// whether any progress was made.
    #[inline]
    fn take_plain_run(&mut self, value: &mut String, stop: &[u8]) -> bool {
        let bytes = &self.src.as_bytes()[self.pos..];
        let len = bytes
            .iter()
            .position(|b| stop.contains(b) || *b == b'\\' || *b == b'\n')
            .unwrap_or(bytes.len());
        if len == 0 {
            return false;
        }
        let run = self.src_slice(self.pos, self.pos + len);
        value.push_str(run);
        self.consume_str(run);
        true
    }

    fn read_string(&mut self) -> Result<Token, LexerError> {
        let start_byte = self.byte_pos();
        let start = Span::with_offsets(start_byte, start_byte, self.line, self.column);

        if self.byte_at(self.pos + 1) == Some(b'"') && self.byte_at(self.pos + 2) == Some(b'"') {
            return self.read_multi_line_string(start_byte, start);
        }

        self.pos += 1; // opening quote
        self.column += 1;

        let mut value = String::new();
        let mut segments: Vec<StringSegment> = Vec::new();
        let mut has_interpolation = false;

        loop {
            self.take_plain_run(&mut value, b"\"$");
            let Some(byte) = self.byte_at(self.pos) else {
                return Err(LexerError::UnterminatedString(start));
            };
            match byte {
                b'"' => {
                    self.pos += 1;
                    self.column += 1;
                    let mut span =
                        Span::with_offsets(start_byte, self.byte_pos(), start.line, start.column);
                    span.end_line = self.line;
                    if has_interpolation {
                        if !value.is_empty() {
                            segments.push(StringSegment::Literal(value));
                        }
                        return Ok(Token::with_span(
                            TokenKind::InterpolatedString(segments),
                            span,
                        ));
                    }
                    return Ok(Token::with_span(TokenKind::StringLiteral(value), span));
                }
                b'$' if self.byte_at(self.pos + 1) == Some(b'{') => {
                    has_interpolation = true;
                    if !value.is_empty() {
                        segments.push(StringSegment::Literal(std::mem::take(&mut value)));
                    }
                    let (expr, expr_line, expr_col) = self.capture_interpolation_expr(start)?;
                    segments.push(StringSegment::Expression(expr, expr_line, expr_col));
                }
                b'$' => {
                    value.push('$');
                    self.pos += 1;
                    self.column += 1;
                }
                b'\\' => {
                    self.pos += 1;
                    self.column += 1;
                    let Some(escaped) = self.bump_char() else {
                        return Err(LexerError::UnterminatedString(start));
                    };
                    if escaped == '\n' {
                        self.line += 1;
                        self.column = 1;
                    }
                    match escaped {
                        'n' => value.push('\n'),
                        'r' => value.push('\r'),
                        't' => value.push('\t'),
                        '0' => value.push('\0'),
                        '\\' => value.push('\\'),
                        '"' => value.push('"'),
                        '$' => value.push('$'),
                        _ => {
                            value.push('\\');
                            value.push(escaped);
                        }
                    }
                }
                b'\n' => return Err(LexerError::UnterminatedString(start)),
                _ => unreachable!("take_plain_run stops only on delimiter bytes"),
            }
        }
    }

    fn read_multi_line_string(
        &mut self,
        start_byte: usize,
        start: Span,
    ) -> Result<Token, LexerError> {
        self.pos += 3; // opening `"""`
        self.column += 3;

        if self.byte_at(self.pos) == Some(b'\n') {
            self.pos += 1;
            self.line += 1;
            self.column = 1;
        }

        let mut value = String::new();
        let mut segments: Vec<StringSegment> = Vec::new();
        let mut has_interpolation = false;

        loop {
            self.take_plain_run(&mut value, b"\"$");
            let Some(byte) = self.byte_at(self.pos) else {
                return Err(LexerError::UnterminatedString(start));
            };
            match byte {
                b'"' if self.byte_at(self.pos + 1) == Some(b'"')
                    && self.byte_at(self.pos + 2) == Some(b'"') =>
                {
                    self.pos += 3;
                    self.column += 3;
                    if has_interpolation {
                        if !value.is_empty() {
                            segments.push(StringSegment::Literal(std::mem::take(&mut value)));
                        }
                        let segments = dedent_segments(segments);
                        let mut span = Span::with_offsets(
                            start_byte,
                            self.byte_pos(),
                            start.line,
                            start.column,
                        );
                        span.end_line = self.line;
                        return Ok(Token::with_span(
                            TokenKind::InterpolatedString(segments),
                            span,
                        ));
                    }
                    let stripped: String = dedent_segments(vec![StringSegment::Literal(value)])
                        .into_iter()
                        .map(|seg| match seg {
                            StringSegment::Literal(text) => text,
                            _ => unreachable!("dedent never invents an expression"),
                        })
                        .collect();
                    let mut span =
                        Span::with_offsets(start_byte, self.byte_pos(), start.line, start.column);
                    span.end_line = self.line;
                    return Ok(Token::with_span(TokenKind::StringLiteral(stripped), span));
                }
                b'$' if self.byte_at(self.pos + 1) == Some(b'{') => {
                    has_interpolation = true;
                    if !value.is_empty() {
                        segments.push(StringSegment::Literal(std::mem::take(&mut value)));
                    }
                    let (expr, expr_line, expr_col) = self.capture_interpolation_expr(start)?;
                    segments.push(StringSegment::Expression(expr, expr_line, expr_col));
                }
                b'\\'
                    if self.byte_at(self.pos + 1) == Some(b'$')
                    && self.byte_at(self.pos + 2) == Some(b'{')
                    // Only an unpaired backslash escapes `${`; pairs remain
                    // literal text.
                    && value.chars().rev().take_while(|ch| *ch == '\\').count() % 2 == 0 =>
                {
                    self.pos += 2; // `\$`
                    self.column += 2;
                    value.push('$');
                }
                b'\n' => {
                    value.push('\n');
                    self.pos += 1;
                    self.line += 1;
                    self.column = 1;
                }
                // A `"` short of `"""`, a bare `$`, or a `\` that does not
                // escape `${`: all literal text.
                _ => {
                    value.push(byte as char);
                    self.pos += 1;
                    self.column += 1;
                }
            }
        }
    }

    /// Return the opening `#` count when `r` is followed by hashes and `"`.
    /// Returns `None` without advancing when the hash run has no closing `"`.
    fn raw_hash_count(&self) -> Option<usize> {
        let mut k = 1; // skip the leading `r`
        let mut hashes = 0;
        while self.byte_at(self.pos + k) == Some(b'#') {
            hashes += 1;
            k += 1;
        }
        if hashes >= 1 && self.byte_at(self.pos + k) == Some(b'"') {
            Some(hashes)
        } else {
            None
        }
    }

    /// Read a hashed raw string without escapes, interpolation, or newlines.
    /// It ends at `"` plus at least `hashes` hashes and consumes exactly that
    /// many hashes, leaving extras in the stream like Rust raw strings.
    /// Quotes lacking enough trailing hashes remain part of the body.
    fn read_raw_string_hashed(&mut self, hashes: usize) -> Result<Token, LexerError> {
        let start_byte = self.byte_pos();
        let start = Span::with_offsets(start_byte, start_byte, self.line, self.column);
        // Consume `r`, the `#` run, and the opening `"`.
        self.pos += 1 + hashes + 1;
        self.column += 1 + hashes + 1;

        let body_start = self.pos;
        while let Some(byte) = self.byte_at(self.pos) {
            match byte {
                b'"' => {
                    // A closing quote only ends the literal if followed by the
                    // matching `#` run; otherwise it is a literal quote.
                    let closed = (1..=hashes).all(|k| self.byte_at(self.pos + k) == Some(b'#'));
                    if closed {
                        let body = self.src_slice(body_start, self.pos);
                        self.pos += 1 + hashes; // closing quote + `#` run
                        self.column += 1 + hashes;
                        return Ok(Token::with_span(
                            TokenKind::RawStringLiteral(body.to_string()),
                            Span::with_offsets(
                                start_byte,
                                self.byte_pos(),
                                start.line,
                                start.column,
                            ),
                        ));
                    }
                    self.pos += 1;
                    self.column += 1;
                }
                b'\n' => return Err(LexerError::UnterminatedString(start)),
                _ => {
                    self.bump_char();
                }
            }
        }
        Err(LexerError::UnterminatedString(start))
    }

    /// Read a raw string `r"..."`: no escape processing, no interpolation.
    fn read_raw_string(&mut self) -> Result<Token, LexerError> {
        let start_byte = self.byte_pos();
        let start = Span::with_offsets(start_byte, start_byte, self.line, self.column);
        self.pos += 2; // `r"`
        self.column += 2;

        let body_start = self.pos;
        while let Some(byte) = self.byte_at(self.pos) {
            match byte {
                b'"' => {
                    let body = self.src_slice(body_start, self.pos);
                    self.pos += 1;
                    self.column += 1;
                    return Ok(Token::with_span(
                        TokenKind::RawStringLiteral(body.to_string()),
                        Span::with_offsets(start_byte, self.byte_pos(), start.line, start.column),
                    ));
                }
                b'\n' => return Err(LexerError::UnterminatedString(start)),
                _ => {
                    self.bump_char();
                }
            }
        }
        Err(LexerError::UnterminatedString(start))
    }

    fn read_number(&mut self) -> Result<Token, LexerError> {
        let start_byte = self.byte_pos();
        let start_col = self.column;
        let num_start = self.pos;
        let mut is_float = false;

        while let Some(byte) = self.byte_at(self.pos) {
            match byte {
                b'0'..=b'9' => {}
                b'.' => {
                    if is_float {
                        break;
                    }
                    // Disambiguate `42.method` (method access) from `42.5`
                    // (float literal).
                    if !self
                        .byte_at(self.pos + 1)
                        .is_some_and(|next| next.is_ascii_digit())
                    {
                        break;
                    }
                    is_float = true;
                }
                _ => break,
            }
            self.pos += 1;
            self.column += 1;
        }

        // An exponent needs a digit, so `1em` stays a number and a name.
        if matches!(self.byte_at(self.pos), Some(b'e' | b'E')) {
            let signed = matches!(self.byte_at(self.pos + 1), Some(b'+' | b'-'));
            let mut end = self.pos + 1 + usize::from(signed);
            if self.byte_at(end).is_some_and(|byte| byte.is_ascii_digit()) {
                while self.byte_at(end).is_some_and(|byte| byte.is_ascii_digit()) {
                    end += 1;
                }
                self.column += end - self.pos;
                self.pos = end;
                is_float = true;
            }
        }

        let num_str = self.src_slice(num_start, self.pos);

        if !is_float {
            if let Some(ms) = self.try_duration_suffix(num_str) {
                return Ok(Token::with_span(
                    TokenKind::DurationLiteral(ms),
                    Span::with_offsets(start_byte, self.byte_pos(), self.line, start_col),
                ));
            }
        }

        let span = Span::with_offsets(start_byte, self.byte_pos(), self.line, start_col);
        if is_float {
            let n: f64 = num_str.parse().unwrap_or(0.0);
            if n.is_infinite() {
                return Err(LexerError::NumberLiteralOutOfRange(
                    num_str.to_string(),
                    span,
                ));
            }
            Ok(Token::with_span(TokenKind::FloatLiteral(n), span))
        } else {
            match num_str.parse::<i64>() {
                Ok(n) => Ok(Token::with_span(TokenKind::IntLiteral(n), span)),
                Err(_) => {
                    // An integer literal that does not fit in i64 is a hard
                    // error, not a silent degrade to a lossy float: the spec
                    // grammar is `int_literal ::= digit+` with no documented
                    // float promotion, and silently widening loses both value
                    // (distinct literals collapse onto the same f64) and type.
                    // The sign is applied later by the parser, so the most
                    // negative i64 must be written as e.g. `-9223372036854775807 - 1`.
                    Err(LexerError::NumberLiteralOutOfRange(
                        num_str.to_string(),
                        span,
                    ))
                }
            }
        }
    }

    /// Parse a duration suffix (ms, s, m, h, d, w) after a number, returning milliseconds.
    fn try_duration_suffix(&mut self, num_str: &str) -> Option<u64> {
        let n: u64 = num_str.parse().ok()?;
        let (suffix_len, ms) = match self.byte_at(self.pos)? {
            // `ms` shadows the `m` fallback, and a boundary miss after `ms`
            // (`1msfoo`) cannot fall back to minutes: the `m` fallback's own
            // boundary check would land on the `s` and miss too, so the whole
            // suffix is rejected — matching identifier-boundary behavior.
            b'm' if self.byte_at(self.pos + 1) == Some(b's') => (2, n),
            b's' => (1, n.saturating_mul(1000)),
            b'm' => (1, n.saturating_mul(60_000)),
            b'h' => (1, n.saturating_mul(3_600_000)),
            b'd' => (1, n.saturating_mul(86_400_000)),
            b'w' => (1, n.saturating_mul(604_800_000)),
            _ => return None,
        };
        if !self.is_duration_suffix_boundary(self.pos + suffix_len) {
            return None;
        }
        self.pos += suffix_len;
        self.column += suffix_len;
        Some(ms)
    }

    /// Whether the char starting at byte `index` (or EOF) ends a duration
    /// suffix: anything Unicode-alphanumeric or `_` continues an identifier
    /// instead.
    fn is_duration_suffix_boundary(&self, index: usize) -> bool {
        match self.char_at(index) {
            None => true,
            Some(ch) => !ch.is_alphanumeric() && ch != '_',
        }
    }

    fn read_identifier(&mut self) -> Token {
        let start_byte = self.byte_pos();
        let start_col = self.column;
        let ident_start = self.pos;

        loop {
            // Scan the ASCII identifier run in one tight pass; only a
            // non-ASCII byte falls back to per-char Unicode classification.
            let bytes = &self.src.as_bytes()[self.pos..];
            let run = bytes
                .iter()
                .position(|&b| !matches!(b, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_'))
                .unwrap_or(bytes.len());
            self.pos += run;
            self.column += run;
            match self.byte_at(self.pos) {
                Some(0x80..) => {
                    let ch = self.char_at(self.pos).expect("pos is a char boundary");
                    if !ch.is_alphanumeric() {
                        break;
                    }
                    self.pos += ch.len_utf8();
                    self.column += 1;
                }
                _ => break,
            }
        }

        let ident = self.src_slice(ident_start, self.pos);
        let kind =
            keyword_token_kind(ident).unwrap_or_else(|| TokenKind::Identifier(ident.to_string()));

        Token::with_span(
            kind,
            Span::with_offsets(start_byte, self.byte_pos(), self.line, start_col),
        )
    }

    /// Lex `..` and `..=`. A run of three dots stays three `Dot` tokens, which
    /// the parser reads as a spread or rest marker.
    fn try_range_op(&mut self) -> Option<Token> {
        if self.byte_at(self.pos)? != b'.' || self.byte_at(self.pos + 1)? != b'.' {
            return None;
        }
        let after_dot_run = self.pos > 0 && self.byte_at(self.pos - 1) == Some(b'.');
        if after_dot_run || self.byte_at(self.pos + 2) == Some(b'.') {
            return None;
        }
        let (kind, len) = if self.byte_at(self.pos + 2) == Some(b'=') {
            (TokenKind::DotDotEq, 3)
        } else {
            (TokenKind::DotDot, 2)
        };
        let start_byte = self.byte_pos();
        let col = self.column;
        self.pos += len;
        self.column += len;
        Some(Token::with_span(
            kind,
            Span::with_offsets(start_byte, self.byte_pos(), self.line, col),
        ))
    }

    fn try_two_char_op(&mut self) -> Option<Token> {
        let ch = self.byte_at(self.pos)?;
        let next = self.byte_at(self.pos + 1)?;

        let kind = match (ch, next) {
            (b'=', b'=') => TokenKind::Eq,
            (b'!', b'=') => TokenKind::Neq,
            (b'&', b'&') => TokenKind::And,
            (b'|', b'|') => TokenKind::Or,
            (b'|', b'>') => TokenKind::Pipe,
            (b'?', b'?') => TokenKind::NilCoal,
            (b'*', b'*') => TokenKind::Pow,
            (b'?', b'.') => TokenKind::QuestionDot,
            (b'-', b'>') => TokenKind::Arrow,
            (b'-', b'=') => TokenKind::MinusAssign,
            (b'+', b'=') => TokenKind::PlusAssign,
            (b'*', b'=') => TokenKind::StarAssign,
            (b'/', b'=') => TokenKind::SlashAssign,
            (b'%', b'=') => TokenKind::PercentAssign,
            (b'<', b'=') => TokenKind::Lte,
            (b'>', b'=') => TokenKind::Gte,
            _ => return None,
        };

        let start_byte = self.byte_pos();
        let col = self.column;
        self.pos += 2;
        self.column += 2;
        Some(Token::with_span(
            kind,
            Span::with_offsets(start_byte, self.byte_pos(), self.line, col),
        ))
    }

    fn single_char_token(byte: u8) -> Option<TokenKind> {
        match byte {
            b'{' => Some(TokenKind::LBrace),
            b'}' => Some(TokenKind::RBrace),
            b'(' => Some(TokenKind::LParen),
            b')' => Some(TokenKind::RParen),
            b'[' => Some(TokenKind::LBracket),
            b']' => Some(TokenKind::RBracket),
            b',' => Some(TokenKind::Comma),
            b':' => Some(TokenKind::Colon),
            b';' => Some(TokenKind::Semicolon),
            b'.' => Some(TokenKind::Dot),
            b'=' => Some(TokenKind::Assign),
            b'!' => Some(TokenKind::Not),
            b'+' => Some(TokenKind::Plus),
            b'-' => Some(TokenKind::Minus),
            b'*' => Some(TokenKind::Star),
            b'/' => Some(TokenKind::Slash),
            b'%' => Some(TokenKind::Percent),
            b'<' => Some(TokenKind::Lt),
            b'>' => Some(TokenKind::Gt),
            b'?' => Some(TokenKind::Question),
            b'|' => Some(TokenKind::Bar),
            b'&' => Some(TokenKind::Amp),
            b'@' => Some(TokenKind::At),
            _ => None,
        }
    }
}

/// Char count with a byte-length fast path for ASCII text.
#[inline]
fn char_count(text: &str) -> usize {
    if text.is_ascii() {
        text.len()
    } else {
        text.chars().count()
    }
}
/// Dedent a multi-line string body, interpolated or not: drop the common
/// leading indent (spaces/tabs) of its non-blank lines, blank whitespace-only
/// lines (so the closing quotes' indentation is never content), and drop the trailing newline before the closing quotes. Indent is
/// judged per source line, so literal text after `${...}` continues its line
/// and keeps its spacing; a line that starts with `${...}` has no indent.
fn dedent_segments(segments: Vec<StringSegment>) -> Vec<StringSegment> {
    let mut lines: Vec<Vec<StringSegment>> = vec![Vec::new()];
    for seg in segments {
        match seg {
            StringSegment::Literal(text) => {
                for (i, part) in text.split('\n').enumerate() {
                    if i > 0 {
                        lines.push(Vec::new());
                    }
                    if !part.is_empty() {
                        lines
                            .last_mut()
                            .expect("non-empty")
                            .push(StringSegment::Literal(part.into()));
                    }
                }
            }
            expr => lines.last_mut().expect("non-empty").push(expr),
        }
    }
    // Leading indent of a non-blank line; `None` for a blank one.
    let indent_of = |line: &[StringSegment]| match line {
        [] => None,
        [StringSegment::Literal(text)] if text.trim().is_empty() => None,
        [StringSegment::Literal(text), ..] => {
            Some(text.chars().take_while(|c| *c == ' ' || *c == '\t').count())
        }
        _ => Some(0),
    };
    if let Some(indent) = lines.iter().filter_map(|line| indent_of(line)).min() {
        for line in &mut lines {
            match indent_of(line) {
                None => line.clear(),
                Some(_) if indent > 0 => {
                    if let Some(StringSegment::Literal(text)) = line.first_mut() {
                        // Indent is ASCII space/tab, so this is a char boundary.
                        text.drain(..indent.min(text.len()));
                    }
                }
                _ => {}
            }
        }
        if lines.len() > 1 && lines.last().is_some_and(Vec::is_empty) {
            lines.pop();
        }
    }
    let mut out: Vec<StringSegment> = Vec::new();
    for (i, line) in lines.into_iter().enumerate() {
        let newline = (i > 0).then(|| StringSegment::Literal("\n".into()));
        for seg in newline.into_iter().chain(line) {
            match (out.last_mut(), seg) {
                (Some(StringSegment::Literal(prev)), StringSegment::Literal(text)) => {
                    prev.push_str(&text);
                }
                (_, StringSegment::Literal(text)) if text.is_empty() => {}
                (_, seg) => out.push(seg),
            }
        }
    }
    out
}

/// Escape `value` so it round-trips as the body of a double-quoted Harn
/// string literal: the lexer's escape set (`\n`, `\r`, `\t`, `\0`, `\\`,
/// `\"`) plus `\$` before `{` so a value containing `${…}` renders as text
/// instead of becoming live interpolation when the generated source is
/// compiled. This is the single source of truth for code generators — the
/// CLI's `harn try` scaffolding and the VM's composition/crystallize
/// codegen had each grown a private copy that forgot `${`, letting a value
/// like `${host_call(...)}` execute.
pub fn escape_string_literal(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            '$' if chars.peek() == Some(&'{') => out.push_str("\\$"),
            _ => out.push(ch),
        }
    }
    out
}

/// Remove a trailing-newline-only literal segment (for multiline strings
/// where the last segment before `"""` is just whitespace).
#[cfg(test)]
mod tests;
