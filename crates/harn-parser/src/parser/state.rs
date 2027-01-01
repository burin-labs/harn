use crate::ast::*;
use crate::operators::OperatorGrammar;
use harn_lexer::{Span, Token, TokenKind};

use super::contextual::{contextual_statement_at, introduces_construct};
use super::error::ParserError;

/// Deepest syntax nesting the parser descends into before refusing the source
/// with a "nesting depth exceeded" error.
pub const MAX_NESTING_DEPTH: usize = 64;

/// Deepest tree an operator or postfix chain may build. Each link of `a + b + c`
/// or `x.f().g()` wraps the links before it, so a long chain is a deep tree that
/// every later pass walks recursively. Release builds walk twice this depth on
/// [`crate::runtime_stack::RUNTIME_STACK_SIZE`]; unoptimized frames are larger
/// and can overflow below the limit.
pub const MAX_CHAIN_DEPTH: usize = 2048;

/// Recursive descent parser for Harn.
pub struct Parser {
    pub(super) tokens: Vec<Token>,
    pub(super) pos: usize,
    pub(super) errors: Vec<ParserError>,
    pub(super) grammar: OperatorGrammar,
    nesting_depth: usize,
    /// Chain depth of the expression parsed so far in the current scope.
    chain_depth: usize,
    #[cfg(test)]
    pub(super) stack_extent: (usize, usize),
    #[cfg(test)]
    pub(super) deepest_nesting: usize,
}

impl Parser {
    pub(super) fn at_module_scope(&self) -> bool {
        self.nesting_depth == 0
    }

    pub fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            pos: 0,
            errors: Vec::new(),
            grammar: OperatorGrammar::CURRENT,
            nesting_depth: 0,
            chain_depth: 0,
            #[cfg(test)]
            stack_extent: (usize::MAX, 0),
            #[cfg(test)]
            deepest_nesting: 0,
        }
    }

    /// Parse with a different operator grammar. Only the syntax migration
    /// uses [`OperatorGrammar::LEGACY`]; everything else parses the language.
    #[must_use]
    pub fn with_operator_grammar(mut self, grammar: OperatorGrammar) -> Self {
        self.grammar = grammar;
        self
    }

    pub(super) fn check_token_nesting_limit(&self) -> Result<(), ParserError> {
        let mut depth = 0usize;
        for token in &self.tokens {
            match token.kind {
                TokenKind::LBrace | TokenKind::LBracket | TokenKind::LParen => {
                    depth += 1;
                    if depth > MAX_NESTING_DEPTH {
                        return Err(ParserError::Unexpected {
                            got: "source nesting depth exceeded".to_string(),
                            expected: format!(
                                "parser nesting depth within {MAX_NESTING_DEPTH} levels"
                            ),
                            span: token.span,
                        });
                    }
                }
                TokenKind::RBrace | TokenKind::RBracket | TokenKind::RParen => {
                    depth = depth.saturating_sub(1);
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Parse one expression whose links call [`Self::add_chain_link`]. The depth
    /// seen by the caller is the deepest of its parts.
    pub(super) fn with_chain<T>(
        &mut self,
        parse: impl FnOnce(&mut Self) -> Result<T, ParserError>,
    ) -> Result<T, ParserError> {
        let outer = std::mem::take(&mut self.chain_depth);
        let result = parse(self);
        self.chain_depth = self.chain_depth.max(outer);
        result
    }

    /// Record that the expression parsed so far became the operand of another
    /// node.
    pub(super) fn add_chain_link(&mut self) -> Result<(), ParserError> {
        self.chain_depth += 1;
        if self.chain_depth <= MAX_CHAIN_DEPTH {
            return Ok(());
        }
        Err(ParserError::Unexpected {
            got: "expression chain too long".to_string(),
            expected: format!(
                "at most {MAX_CHAIN_DEPTH} chained operators; split the expression with \
                 intermediate bindings or build a list and join it"
            ),
            span: self.current_span(),
        })
    }

    pub(super) fn current_span(&self) -> Span {
        self.tokens
            .get(self.pos)
            .map(|t| t.span)
            .unwrap_or(Span::dummy())
    }

    pub(super) fn current_kind(&self) -> Option<&TokenKind> {
        self.tokens.get(self.pos).map(|t| &t.kind)
    }

    pub(super) fn prev_span(&self) -> Span {
        if self.pos > 0 {
            self.tokens[self.pos - 1].span
        } else {
            Span::dummy()
        }
    }

    /// Span of the most recently consumed *non-newline* token. Useful when
    /// computing a node's end span after the parser has already consumed
    /// trailing newlines (e.g. while looking ahead for an optional `else` /
    /// `catch` / `finally` clause). Using `prev_span()` in that position
    /// would report a newline token whose `end_line` is past the visual end
    /// of the node, which downstream tools (notably the formatter) interpret
    /// as belonging to the node.
    pub(super) fn last_non_newline_span(&self) -> Span {
        let mut i = self.pos;
        while i > 0 {
            i -= 1;
            if self.tokens[i].kind != TokenKind::Newline {
                return self.tokens[i].span;
            }
        }
        Span::dummy()
    }

    /// Parse a complete .harn file. Reports multiple errors via recovery.
    pub fn parse(&mut self) -> Result<Vec<SNode>, ParserError> {
        crate::analysis::record_parse_run();
        self.check_token_nesting_limit()?;

        let mut nodes = Vec::new();
        self.skip_newlines();

        while !self.is_at_end() {
            // Recovery may leave us pointing at a stray `}` at top level; skip it.
            if self.check(&TokenKind::RBrace) {
                self.advance();
                self.skip_newlines();
                continue;
            }

            let result = if self.check(&TokenKind::Import) {
                self.parse_import()
            } else if self.check(&TokenKind::At) {
                self.parse_attributed_decl()
            } else if self.check(&TokenKind::Pipeline) {
                self.parse_pipeline()
            } else if self.check_contextual_construct("eval_pack") {
                self.parse_eval_pack_decl(false)
            } else {
                self.parse_statement()
            };

            match result {
                Ok(node) => {
                    let end_line = node.span.end_line;
                    nodes.push(node);
                    let consumed_sep = self.consume_statement_separator();
                    if !consumed_sep && !self.is_at_end() {
                        self.require_statement_separator(end_line, "top-level item")?;
                    }
                }
                Err(err) => {
                    self.errors.push(err);
                    self.synchronize();
                }
            }
        }

        if let Some(first) = self.errors.first() {
            return Err(first.clone());
        }
        Ok(nodes)
    }

    /// Return all accumulated parser errors (after `parse()` returns).
    pub fn all_errors(&self) -> &[ParserError] {
        &self.errors
    }

    /// The contextual statement keyword at the current position, if the
    /// current identifier introduces one.
    pub(super) fn current_contextual_statement(&self) -> Option<&'static str> {
        contextual_statement_at(&self.tokens, self.pos)
    }

    /// Check if the current token is one that starts a statement.
    pub(super) fn is_statement_start(&self) -> bool {
        if matches!(self.current_kind(), Some(TokenKind::Identifier(_))) {
            return self.current_contextual_statement().is_some();
        }
        matches!(
            self.current_kind(),
            Some(
                TokenKind::Let
                    | TokenKind::Const
                    | TokenKind::Var
                    | TokenKind::If
                    | TokenKind::For
                    | TokenKind::While
                    | TokenKind::Match
                    | TokenKind::Retry
                    | TokenKind::Return
                    | TokenKind::Throw
                    | TokenKind::Fn
                    | TokenKind::Pub
                    | TokenKind::Try
                    | TokenKind::Pipeline
                    | TokenKind::Import
                    | TokenKind::Parallel
                    | TokenKind::Enum
                    | TokenKind::Struct
                    | TokenKind::Interface
                    | TokenKind::Guard
                    | TokenKind::Yield
                    | TokenKind::Defer
                    | TokenKind::Break
                    | TokenKind::Continue
                    | TokenKind::Impl
            )
        )
    }

    /// Advance past tokens until we reach a likely statement boundary.
    pub(super) fn synchronize(&mut self) {
        while !self.is_at_end() {
            if self.check(&TokenKind::Semicolon) {
                self.advance();
                self.skip_newlines();
                return;
            }
            if self.check(&TokenKind::Newline) {
                self.advance();
                if self.is_at_end() || self.is_statement_start() {
                    return;
                }
                continue;
            }
            if self.check(&TokenKind::RBrace) {
                return;
            }
            self.advance();
        }
    }

    pub(super) fn is_at_end(&self) -> bool {
        self.pos >= self.tokens.len()
            || matches!(self.tokens.get(self.pos), Some(t) if t.kind == TokenKind::Eof)
    }

    pub(super) fn current(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    pub(super) fn peek_kind(&self) -> Option<&TokenKind> {
        self.tokens.get(self.pos + 1).map(|t| &t.kind)
    }

    pub(super) fn peek_kind_at(&self, offset: usize) -> Option<&TokenKind> {
        self.tokens.get(self.pos + offset).map(|t| &t.kind)
    }

    pub(super) fn check(&self, kind: &TokenKind) -> bool {
        self.current()
            .map(|t| std::mem::discriminant(&t.kind) == std::mem::discriminant(kind))
            .unwrap_or(false)
    }

    /// Check for `kind`, skipping newlines first; used for binary operators
    /// like `||` and `&&` that can span lines.
    pub(super) fn check_skip_newlines(&mut self, kind: &TokenKind) -> bool {
        let saved = self.pos;
        self.skip_newlines();
        if self.check(kind) {
            true
        } else {
            self.pos = saved;
            false
        }
    }

    /// Check if current token is an identifier with the given name (without consuming it).
    pub(super) fn check_identifier(&self, name: &str) -> bool {
        matches!(self.current().map(|t| &t.kind), Some(TokenKind::Identifier(s)) if s == name)
    }

    /// `gen` is contextual so existing identifiers named `gen` keep working.
    /// It starts a stream declaration only when followed by `fn`.
    pub(super) fn check_contextual_gen_fn(&self) -> bool {
        if !self.check_identifier("gen") {
            return false;
        }
        matches!(
            self.tokens.get(self.pos + 1).map(|t| &t.kind),
            Some(TokenKind::Fn)
        )
    }

    /// Whether the current identifier `name` introduces its contextual
    /// construct rather than naming a value. See [`contextual_statement_at`].
    pub(super) fn check_contextual_construct(&self, name: &str) -> bool {
        introduces_construct(&self.tokens, self.pos, name)
    }

    pub(super) fn advance(&mut self) {
        if self.pos < self.tokens.len() {
            self.pos += 1;
        }
    }

    pub(super) fn consume(
        &mut self,
        kind: &TokenKind,
        expected: &str,
    ) -> Result<Token, ParserError> {
        self.skip_newlines();
        let tok = self.current().ok_or_else(|| self.make_error(expected))?;
        if std::mem::discriminant(&tok.kind) != std::mem::discriminant(kind) {
            return Err(self.make_error(expected));
        }
        let tok = tok.clone();
        self.advance();
        Ok(tok)
    }

    pub(super) fn consume_identifier(&mut self, expected: &str) -> Result<String, ParserError> {
        self.skip_newlines();
        let tok = self.current().ok_or_else(|| self.make_error(expected))?;
        if let TokenKind::Identifier(name) = &tok.kind {
            let name = name.clone();
            self.advance();
            Ok(name)
        } else {
            // Distinguish reserved-keyword misuse (e.g. `for tool in list`) from
            // a general unexpected token so the error is actionable.
            let kw_name = harn_lexer::KEYWORDS
                .iter()
                .find(|&&kw| kw == tok.kind.to_string());
            if let Some(kw) = kw_name {
                Err(ParserError::Unexpected {
                    got: format!("'{kw}' (reserved keyword)"),
                    expected: expected.into(),
                    span: tok.span,
                })
            } else {
                Err(self.make_error(expected))
            }
        }
    }

    pub(super) fn consume_contextual_keyword(
        &mut self,
        name: &str,
        expected: &str,
    ) -> Result<Token, ParserError> {
        self.skip_newlines();
        let tok = self.current().ok_or_else(|| self.make_error(expected))?;
        if matches!(&tok.kind, TokenKind::Identifier(id) if id == name) {
            let tok = tok.clone();
            self.advance();
            Ok(tok)
        } else {
            Err(self.make_error(expected))
        }
    }

    /// Like `consume_identifier`, but also accepts keywords as identifiers.
    /// Used for property access (e.g., `obj.type`) and dict keys where
    /// keywords are valid member names.
    pub(super) fn consume_identifier_or_keyword(
        &mut self,
        expected: &str,
    ) -> Result<String, ParserError> {
        self.skip_newlines();
        let tok = self.current().ok_or_else(|| self.make_error(expected))?;
        if let TokenKind::Identifier(name) = &tok.kind {
            let name = name.clone();
            self.advance();
            return Ok(name);
        }
        let name = match &tok.kind {
            TokenKind::Pipeline => "pipeline",
            TokenKind::Extends => "extends",
            TokenKind::Override => "override",
            TokenKind::Let => "let",
            TokenKind::Const => "const",
            TokenKind::Var => "var",
            TokenKind::If => "if",
            TokenKind::Else => "else",
            TokenKind::For => "for",
            TokenKind::In => "in",
            TokenKind::Match => "match",
            TokenKind::Retry => "retry",
            TokenKind::Parallel => "parallel",
            TokenKind::Return => "return",
            TokenKind::Import => "import",
            TokenKind::True => "true",
            TokenKind::False => "false",
            TokenKind::Nil => "nil",
            TokenKind::Try => "try",
            TokenKind::Catch => "catch",
            TokenKind::Throw => "throw",
            TokenKind::Finally => "finally",
            TokenKind::Fn => "fn",
            TokenKind::Spawn => "spawn",
            TokenKind::While => "while",
            TokenKind::TypeKw => "type",
            TokenKind::Enum => "enum",
            TokenKind::Struct => "struct",
            TokenKind::Interface => "interface",
            TokenKind::Pub => "pub",
            TokenKind::Guard => "guard",
            TokenKind::Defer => "defer",
            TokenKind::Yield => "yield",
            TokenKind::Break => "break",
            TokenKind::Continue => "continue",
            TokenKind::Impl => "impl",
            _ => return Err(self.make_error(expected)),
        };
        let name = name.to_string();
        self.advance();
        Ok(name)
    }

    pub(super) fn skip_newlines(&mut self) {
        while self.pos < self.tokens.len() && self.tokens[self.pos].kind == TokenKind::Newline {
            self.pos += 1;
        }
    }

    /// Consume an optional semicolon statement separator followed by any
    /// number of newlines, or one-or-more newlines on their own.
    ///
    /// This is intentionally narrower than `skip_newlines()`: semicolons are
    /// only legal between already-parsed list items, not in arbitrary parse
    /// positions.
    pub(super) fn consume_statement_separator(&mut self) -> bool {
        let mut consumed = false;
        if self.check(&TokenKind::Semicolon) {
            self.advance();
            consumed = true;
        }
        let start = self.pos;
        self.skip_newlines();
        consumed || self.pos != start
    }

    pub(super) fn require_statement_separator(
        &self,
        prev_end_line: usize,
        expected_item: &str,
    ) -> Result<(), ParserError> {
        let Some(tok) = self.current() else {
            return Ok(());
        };
        if tok.kind == TokenKind::Eof || tok.span.line != prev_end_line {
            return Ok(());
        }
        Err(ParserError::Unexpected {
            got: tok.kind.to_string(),
            expected: format!("{expected_item} separator (`;` or newline)"),
            span: tok.span,
        })
    }

    pub(super) fn make_error(&self, expected: &str) -> ParserError {
        if let Some(tok) = self.tokens.get(self.pos) {
            if tok.kind == TokenKind::Eof {
                return ParserError::UnexpectedEof {
                    expected: expected.into(),
                    span: tok.span,
                };
            }
            ParserError::Unexpected {
                got: tok.kind.to_string(),
                expected: expected.into(),
                span: tok.span,
            }
        } else {
            ParserError::UnexpectedEof {
                expected: expected.into(),
                span: self.prev_span(),
            }
        }
    }

    pub(super) fn error(&self, expected: &str) -> ParserError {
        self.make_error(expected)
    }

    pub(super) fn with_nesting<T>(
        &mut self,
        context: &'static str,
        f: impl FnOnce(&mut Self) -> Result<T, ParserError>,
    ) -> Result<T, ParserError> {
        #[cfg(test)]
        self.record_stack_position();
        if self.nesting_depth >= MAX_NESTING_DEPTH {
            return Err(self.nesting_limit_error(context));
        }
        self.nesting_depth += 1;
        let result = f(self);
        self.nesting_depth = self.nesting_depth.saturating_sub(1);
        result
    }

    #[cold]
    #[inline(never)]
    fn nesting_limit_error(&self, context: &'static str) -> ParserError {
        ParserError::Unexpected {
            got: format!("{context} nesting depth exceeded"),
            expected: format!("parser nesting depth within {MAX_NESTING_DEPTH} levels"),
            span: self.current_span(),
        }
    }

    #[cfg(test)]
    #[inline(never)]
    pub(super) fn record_stack_position(&mut self) {
        let marker = 0u8;
        let address = std::ptr::from_ref(std::hint::black_box(&marker)) as usize;
        self.stack_extent.0 = self.stack_extent.0.min(address);
        self.stack_extent.1 = self.stack_extent.1.max(address);
        self.deepest_nesting = self.deepest_nesting.max(self.nesting_depth);
    }
}
