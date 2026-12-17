use std::fmt;
use std::str::FromStr;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::capabilities::Capabilities;
use crate::error::{OptikosError, OptikosResult};
use crate::geometry::BoundingBox;
use crate::node::{NodeValue, UiNode, REDACTED_VALUE};
use crate::role::Role;
use crate::snapshot::UiSnapshot;

/// Maximum allowed character length for `/regex/` selector patterns (SPEC §5.3.B).
pub const MAX_REGEX_PATTERN_LEN: usize = 256;

/// Dual-mode target address accepted by actions and subtree queries (SPEC §5.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum NodeTarget {
    /// Ephemeral per-snapshot session reference (`@14` / `ref: 14`).
    RefId(u32),
    /// Deterministic 64-bit structural fingerprint (`#a4f902c18e7b1104`).
    StableHash(u64),
    /// Declarative selector predicate evaluated on demand (`role=Button && name~="Save"`).
    Query(SelectorQuery),
}

impl NodeTarget {
    /// Parses a target string starting with `@<u32>`, `#<hex_u64>`, or a `SelectorQuery` expression.
    pub fn parse(input: &str) -> OptikosResult<Self> {
        let trimmed = input.trim();
        if let Some(rest) = trimmed.strip_prefix('@') {
            let ref_id = rest.parse::<u32>().map_err(|_| OptikosError::InvalidSelector {
                offset: 1,
                reason: format!("invalid @ref identifier '{trimmed}'"),
            })?;
            return Ok(Self::RefId(ref_id));
        }

        if let Some(rest) = trimmed.strip_prefix('#') {
            let hash = u64::from_str_radix(rest, 16).map_err(|_| OptikosError::InvalidSelector {
                offset: 1,
                reason: format!("invalid 64-bit hex #stable_hash '{trimmed}'"),
            })?;
            return Ok(Self::StableHash(hash));
        }

        Ok(Self::Query(SelectorQuery::parse(trimmed)?))
    }
}

impl fmt::Display for NodeTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RefId(id) => write!(f, "@{id}"),
            Self::StableHash(hash) => write!(f, "#{hash:016x}"),
            Self::Query(query) => write!(f, "{query}"),
        }
    }
}

/// String comparison operator supported in `SelectorQuery` predicates (SPEC §5.3.A).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StringOp {
    /// Case-insensitive exact match (`=`).
    EqIgnoreCase,
    /// Case-sensitive exact match (`==`).
    EqExact,
    /// Case-insensitive inequality (`!=`).
    NotEq,
    /// Case-insensitive substring containment (`~=`).
    Contains,
    /// Case-insensitive prefix match (`^=`).
    StartsWith,
    /// Case-insensitive suffix match (`$=`).
    EndsWith,
    /// Linear-time regular expression match (`/regex/`), capped at 256 chars (SPEC §5.3.B).
    Regex,
}

impl StringOp {
    #[must_use]
    pub fn matches(&self, candidate: &str, pattern: &str) -> bool {
        match self {
            Self::EqIgnoreCase => candidate.eq_ignore_ascii_case(pattern),
            Self::EqExact => candidate == pattern,
            Self::NotEq => !candidate.eq_ignore_ascii_case(pattern),
            Self::Contains => candidate
                .to_ascii_lowercase()
                .contains(&pattern.to_ascii_lowercase()),
            Self::StartsWith => candidate
                .to_ascii_lowercase()
                .starts_with(&pattern.to_ascii_lowercase()),
            Self::EndsWith => candidate
                .to_ascii_lowercase()
                .ends_with(&pattern.to_ascii_lowercase()),
            Self::Regex => Regex::new(pattern)
                .map(|re| re.is_match(candidate))
                .unwrap_or(false),
        }
    }
}

/// Atomic node predicate leaf in the `SelectorQuery` AST (SPEC §5.3.A).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Predicate {
    RoleEq(Role),
    RoleNotEq(Role),
    RoleIn(Vec<Role>),
    Name(StringOp, String),
    Value(StringOp, String),
    Description(StringOp, String),
    AutomationId(StringOp, String),
    HasCapability(Capabilities),
    NotCapability(Capabilities),
    BoundsVisible,
    BoundsWithin { x: i32, y: i32, width: u32, height: u32 },
}

impl Predicate {
    #[must_use]
    pub fn matches(&self, node: &UiNode) -> bool {
        match self {
            Self::RoleEq(r) => node.role == *r,
            Self::RoleNotEq(r) => node.role != *r,
            Self::RoleIn(roles) => roles.contains(&node.role),
            Self::Name(op, pat) => node
                .name
                .as_deref()
                .is_some_and(|n| op.matches(n, pat)),
            Self::Value(op, pat) => {
                if node.capabilities.contains(Capabilities::PASSWORD) {
                    return false;
                }
                match &node.value {
                    Some(NodeValue::Text { text, .. }) if text != REDACTED_VALUE => {
                        op.matches(text, pat)
                    }
                    Some(NodeValue::Range { current, .. }) => op.matches(&current.to_string(), pat),
                    Some(NodeValue::Toggle(state)) => op.matches(&format!("{state:?}"), pat),
                    _ => false,
                }
            }
            Self::Description(op, pat) => node
                .description
                .as_deref()
                .is_some_and(|d| op.matches(d, pat)),
            Self::AutomationId(op, pat) => node
                .automation_id()
                .is_some_and(|id| op.matches(id, pat)),
            Self::HasCapability(cap) => node.capabilities.contains(*cap),
            Self::NotCapability(cap) => !node.capabilities.contains(*cap),
            Self::BoundsVisible => {
                !node.capabilities.is_obscured()
                    && node.bounds.as_ref().is_some_and(|b| !b.is_empty())
            }
            Self::BoundsWithin {
                x,
                y,
                width,
                height,
            } => {
                let region = BoundingBox::from_physical(*x, *y, *width, *height, 1.0);
                node.bounds.as_ref().is_some_and(|b| b.is_within(&region))
            }
        }
    }
}

/// Composable boolean and structural selector AST (SPEC §5.3.B).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum SelectorExpr {
    Atom(Predicate),
    Not(Box<SelectorExpr>),
    And(Box<SelectorExpr>, Box<SelectorExpr>),
    Or(Box<SelectorExpr>, Box<SelectorExpr>),
    /// `ancestor >> descendant`
    Descendant(Box<SelectorExpr>, Box<SelectorExpr>),
    /// `parent > direct_child`
    Child(Box<SelectorExpr>, Box<SelectorExpr>),
}

/// Positional/ordinal filter suffix (`:first`, `:last`, `:nth(k)`, `:limit(n)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PositionalFilter {
    First,
    Last,
    Nth(usize),
    Limit(usize),
}

/// Compiled declarative `SelectorQuery` (SPEC §5.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectorQuery {
    pub raw: String,
    pub expr: SelectorExpr,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub positional: Option<PositionalFilter>,
}

impl SelectorQuery {
    /// Parses a `SelectorQuery` DSL string into a validated AST.
    pub fn parse(input: &str) -> OptikosResult<Self> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(OptikosError::InvalidSelector {
                offset: 0,
                reason: "selector query cannot be empty".into(),
            });
        }

        let (body, positional) = extract_positional_suffix(trimmed)?;
        let tokens = tokenize(body)?;
        let mut parser = Parser::new(&tokens);
        let expr = parser.parse_or()?;
        if let Some(tok) = parser.peek() {
            return Err(OptikosError::InvalidSelector {
                offset: tok.offset,
                reason: format!("unexpected trailing token '{}'", tok.lexeme),
            });
        }

        Ok(Self {
            raw: trimmed.to_owned(),
            expr,
            positional,
        })
    }

    /// Evaluates this selector against a captured `UiSnapshot` in pre-order traversal,
    /// returning all matching nodes after applying any positional modifier.
    #[must_use]
    pub fn evaluate<'a>(&self, snapshot: &'a UiSnapshot) -> Vec<&'a UiNode> {
        let mut matches = Vec::new();
        let mut ancestors: Vec<&'a UiNode> = Vec::new();
        for root in &snapshot.roots {
            eval_recursive(root, &self.expr, &mut ancestors, &mut matches);
        }

        match self.positional {
            Some(PositionalFilter::First) => matches.into_iter().take(1).collect(),
            Some(PositionalFilter::Last) => matches.into_iter().last().into_iter().collect(),
            Some(PositionalFilter::Nth(k)) => matches.into_iter().nth(k).into_iter().collect(),
            Some(PositionalFilter::Limit(n)) => matches.into_iter().take(n).collect(),
            None => matches,
        }
    }
}

impl FromStr for SelectorQuery {
    type Err = OptikosError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl fmt::Display for SelectorQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.raw)
    }
}

fn eval_recursive<'a>(
    node: &'a UiNode,
    expr: &SelectorExpr,
    ancestors: &mut Vec<&'a UiNode>,
    out: &mut Vec<&'a UiNode>,
) {
    if matches_with_ancestors(node, expr, ancestors) {
        out.push(node);
    }

    ancestors.push(node);
    for child in &node.children {
        eval_recursive(child, expr, ancestors, out);
    }
    ancestors.pop();
}

fn matches_with_ancestors(node: &UiNode, expr: &SelectorExpr, ancestors: &[&UiNode]) -> bool {
    match expr {
        SelectorExpr::Atom(pred) => pred.matches(node),
        SelectorExpr::Not(inner) => !matches_with_ancestors(node, inner, ancestors),
        SelectorExpr::And(lhs, rhs) => {
            matches_with_ancestors(node, lhs, ancestors)
                && matches_with_ancestors(node, rhs, ancestors)
        }
        SelectorExpr::Or(lhs, rhs) => {
            matches_with_ancestors(node, lhs, ancestors)
                || matches_with_ancestors(node, rhs, ancestors)
        }
        SelectorExpr::Child(parent_expr, child_expr) => {
            if !matches_with_ancestors(node, child_expr, ancestors) {
                return false;
            }
            if let Some((&parent, parent_ancestors)) = ancestors.split_last() {
                matches_with_ancestors(parent, parent_expr, parent_ancestors)
            } else {
                false
            }
        }
        SelectorExpr::Descendant(anc_expr, desc_expr) => {
            if !matches_with_ancestors(node, desc_expr, ancestors) {
                return false;
            }
            for idx in 0..ancestors.len() {
                if matches_with_ancestors(ancestors[idx], anc_expr, &ancestors[..idx]) {
                    return true;
                }
            }
            false
        }
    }
}

fn extract_positional_suffix(input: &str) -> OptikosResult<(&str, Option<PositionalFilter>)> {
    // Only split on `:first`, `:last`, `:nth(...)`, `:limit(...)` outside quoted strings and regexes.
    let mut in_quotes = false;
    let mut in_regex = false;
    let mut escaped = false;
    let mut colon_pos = None;
    for (idx, ch) in input.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if (in_quotes || in_regex) && ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' && !in_regex {
            in_quotes = !in_quotes;
        } else if ch == '/' && !in_quotes {
            in_regex = !in_regex;
        } else if ch == ':' && !in_quotes && !in_regex {
            colon_pos = Some(idx);
        }
    }

    let Some(pos) = colon_pos else {
        return Ok((input, None));
    };

    let suffix = input[pos + 1..].trim();
    let prefix = input[..pos].trim();
    if suffix.eq_ignore_ascii_case("first") {
        return Ok((prefix, Some(PositionalFilter::First)));
    }
    if suffix.eq_ignore_ascii_case("last") {
        return Ok((prefix, Some(PositionalFilter::Last)));
    }
    if let Some(arg) = suffix
        .strip_prefix("nth(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let k = arg.trim().parse::<usize>().map_err(|_| OptikosError::InvalidSelector {
            offset: pos,
            reason: format!("invalid :nth({arg}) index"),
        })?;
        return Ok((prefix, Some(PositionalFilter::Nth(k))));
    }
    if let Some(arg) = suffix
        .strip_prefix("limit(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let n = arg.trim().parse::<usize>().map_err(|_| OptikosError::InvalidSelector {
            offset: pos,
            reason: format!("invalid :limit({arg}) count"),
        })?;
        return Ok((prefix, Some(PositionalFilter::Limit(n))));
    }

    Err(OptikosError::InvalidSelector {
        offset: pos,
        reason: format!("unknown positional modifier ':{suffix}'"),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokenKind {
    Ident(String),
    Str(String),
    Regex(String),
    LParen,
    RParen,
    LBracket,
    RBracket,
    Comma,
    Bang,
    AndAnd,
    OrOr,
    Descendant,
    Child,
    Eq,
    EqEq,
    NotEq,
    Contains,
    StartsWith,
    EndsWith,
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokenKind,
    lexeme: String,
    offset: usize,
}

fn tokenize(input: &str) -> OptikosResult<Vec<Token>> {
    let mut tokens = Vec::new();
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        let ch = bytes[i] as char;
        if ch.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        let start = i;
        if ch == '"' {
            i += 1;
            let mut val = String::new();
            let mut closed = false;
            while i < bytes.len() {
                let c = input[i..].chars().next().unwrap();
                if c == '\\' && i + 1 < bytes.len() {
                    i += 1;
                    let esc = input[i..].chars().next().unwrap();
                    val.push(esc);
                    i += esc.len_utf8();
                } else if c == '"' {
                    i += 1;
                    closed = true;
                    break;
                } else {
                    val.push(c);
                    i += c.len_utf8();
                }
            }
            if !closed {
                return Err(OptikosError::InvalidSelector {
                    offset: start,
                    reason: "unterminated string literal".into(),
                });
            }
            tokens.push(Token {
                kind: TokenKind::Str(val.clone()),
                lexeme: val,
                offset: start,
            });
            continue;
        }

        if ch == '/' {
            i += 1;
            let mut pattern = String::new();
            let mut closed = false;
            while i < bytes.len() {
                let c = input[i..].chars().next().unwrap();
                if c == '\\' && i + 1 < bytes.len() {
                    i += 1;
                    let esc = input[i..].chars().next().unwrap();
                    if esc != '/' {
                        pattern.push('\\');
                    }
                    pattern.push(esc);
                    i += esc.len_utf8();
                } else if c == '/' {
                    i += 1;
                    closed = true;
                    break;
                } else {
                    pattern.push(c);
                    i += c.len_utf8();
                }
            }
            if !closed {
                return Err(OptikosError::InvalidSelector {
                    offset: start,
                    reason: "unterminated regex literal".into(),
                });
            }
            if pattern.chars().count() > MAX_REGEX_PATTERN_LEN {
                return Err(OptikosError::InvalidSelector {
                    offset: start,
                    reason: format!(
                        "regex pattern exceeds maximum length of {MAX_REGEX_PATTERN_LEN} characters"
                    ),
                });
            }
            if let Err(err) = Regex::new(&pattern) {
                return Err(OptikosError::InvalidSelector {
                    offset: start,
                    reason: format!("invalid regex pattern '/{pattern}/': {err}"),
                });
            }
            tokens.push(Token {
                kind: TokenKind::Regex(pattern.clone()),
                lexeme: format!("/{pattern}/"),
                offset: start,
            });
            continue;
        }

        let two = input.get(i..i + 2);
        if let Some(pair) = two {
            let kind = match pair {
                "&&" => Some(TokenKind::AndAnd),
                "||" => Some(TokenKind::OrOr),
                ">>" => Some(TokenKind::Descendant),
                "==" => Some(TokenKind::EqEq),
                "!=" => Some(TokenKind::NotEq),
                "~=" => Some(TokenKind::Contains),
                "^=" => Some(TokenKind::StartsWith),
                "$=" => Some(TokenKind::EndsWith),
                _ => None,
            };
            if let Some(k) = kind {
                tokens.push(Token {
                    kind: k,
                    lexeme: pair.to_owned(),
                    offset: start,
                });
                i += 2;
                continue;
            }
        }

        let single = match ch {
            '(' => Some(TokenKind::LParen),
            ')' => Some(TokenKind::RParen),
            '[' => Some(TokenKind::LBracket),
            ']' => Some(TokenKind::RBracket),
            ',' => Some(TokenKind::Comma),
            '!' => Some(TokenKind::Bang),
            '>' => Some(TokenKind::Child),
            '=' => Some(TokenKind::Eq),
            _ => None,
        };
        if let Some(k) = single {
            tokens.push(Token {
                kind: k,
                lexeme: ch.to_string(),
                offset: start,
            });
            i += 1;
            continue;
        }

        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            while i < bytes.len() {
                let c = bytes[i] as char;
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    i += 1;
                } else {
                    break;
                }
            }
            let ident = input[start..i].to_owned();
            tokens.push(Token {
                kind: TokenKind::Ident(ident.clone()),
                lexeme: ident,
                offset: start,
            });
            continue;
        }

        return Err(OptikosError::InvalidSelector {
            offset: start,
            reason: format!("unexpected character '{ch}'"),
        });
    }

    Ok(tokens)
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(tokens: &'a [Token]) -> Self {
        Self { tokens, pos: 0 }
    }

    fn peek(&self) -> Option<&'a Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<&'a Token> {
        let tok = self.tokens.get(self.pos);
        if tok.is_some() {
            self.pos += 1;
        }
        tok
    }

    fn parse_or(&mut self) -> OptikosResult<SelectorExpr> {
        let mut lhs = self.parse_and()?;
        while matches!(self.peek().map(|t| &t.kind), Some(TokenKind::OrOr)) {
            self.next();
            let rhs = self.parse_and()?;
            lhs = SelectorExpr::Or(Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> OptikosResult<SelectorExpr> {
        let mut lhs = self.parse_structural()?;
        while matches!(self.peek().map(|t| &t.kind), Some(TokenKind::AndAnd)) {
            self.next();
            let rhs = self.parse_structural()?;
            lhs = SelectorExpr::And(Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_structural(&mut self) -> OptikosResult<SelectorExpr> {
        let mut lhs = self.parse_unary()?;
        loop {
            match self.peek().map(|t| &t.kind) {
                Some(TokenKind::Descendant) => {
                    self.next();
                    let rhs = self.parse_unary()?;
                    lhs = SelectorExpr::Descendant(Box::new(lhs), Box::new(rhs));
                }
                Some(TokenKind::Child) => {
                    self.next();
                    let rhs = self.parse_unary()?;
                    lhs = SelectorExpr::Child(Box::new(lhs), Box::new(rhs));
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> OptikosResult<SelectorExpr> {
        if matches!(self.peek().map(|t| &t.kind), Some(TokenKind::Bang)) {
            self.next();
            let inner = self.parse_unary()?;
            return Ok(SelectorExpr::Not(Box::new(inner)));
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> OptikosResult<SelectorExpr> {
        let Some(tok) = self.next() else {
            return Err(OptikosError::InvalidSelector {
                offset: 0,
                reason: "unexpected end of selector expression".into(),
            });
        };

        if tok.kind == TokenKind::LParen {
            let inner = self.parse_or()?;
            match self.next() {
                Some(t) if t.kind == TokenKind::RParen => return Ok(inner),
                other => {
                    return Err(OptikosError::InvalidSelector {
                        offset: other.map_or(tok.offset, |t| t.offset),
                        reason: "expected closing ')'".into(),
                    });
                }
            }
        }

        let TokenKind::Ident(field) = &tok.kind else {
            return Err(OptikosError::InvalidSelector {
                offset: tok.offset,
                reason: format!("expected predicate field, found '{}'", tok.lexeme),
            });
        };

        match field.to_ascii_lowercase().as_str() {
            "role" => self.parse_role_predicate(tok.offset),
            "name" => {
                let (op, val) = self.parse_string_op_and_value()?;
                Ok(SelectorExpr::Atom(Predicate::Name(op, val)))
            }
            "value" => {
                let (op, val) = self.parse_string_op_and_value()?;
                Ok(SelectorExpr::Atom(Predicate::Value(op, val)))
            }
            "description" => {
                let (op, val) = self.parse_string_op_and_value()?;
                Ok(SelectorExpr::Atom(Predicate::Description(op, val)))
            }
            "id" => {
                let (op, val) = self.parse_string_op_and_value()?;
                Ok(SelectorExpr::Atom(Predicate::AutomationId(op, val)))
            }
            "cap" => self.parse_cap_predicate(tok.offset),
            "bounds" => self.parse_bounds_predicate(tok.offset),
            _ => Err(OptikosError::InvalidSelector {
                offset: tok.offset,
                reason: format!("unknown predicate field '{field}'"),
            }),
        }
    }

    fn parse_string_op_and_value(&mut self) -> OptikosResult<(StringOp, String)> {
        if let Some(Token {
                        kind: TokenKind::Regex(pat),
                        ..
                    }) = self.peek()
        {
            let pat = pat.clone();
            self.next();
            return Ok((StringOp::Regex, pat));
        }
        let op = self.parse_string_op()?;
        let val = self.parse_string_literal()?;
        Ok((op, val))
    }

    fn parse_role_predicate(&mut self, offset: usize) -> OptikosResult<SelectorExpr> {
        let Some(op_tok) = self.next() else {
            return Err(OptikosError::InvalidSelector {
                offset,
                reason: "expected '=', '!=', or 'in' after 'role'".into(),
            });
        };

        match &op_tok.kind {
            TokenKind::Eq => Ok(SelectorExpr::Atom(Predicate::RoleEq(self.parse_role_ident()?))),
            TokenKind::NotEq => Ok(SelectorExpr::Atom(Predicate::RoleNotEq(
                self.parse_role_ident()?,
            ))),
            TokenKind::Ident(kw) if kw.eq_ignore_ascii_case("in") => {
                let open = self.next();
                if !matches!(open.map(|t| &t.kind), Some(TokenKind::LBracket)) {
                    return Err(OptikosError::InvalidSelector {
                        offset: op_tok.offset,
                        reason: "expected '[' after 'role in'".into(),
                    });
                }
                let mut roles = Vec::new();
                loop {
                    roles.push(self.parse_role_ident()?);
                    match self.next() {
                        Some(t) if t.kind == TokenKind::Comma => continue,
                        Some(t) if t.kind == TokenKind::RBracket => break,
                        other => {
                            return Err(OptikosError::InvalidSelector {
                                offset: other.map_or(op_tok.offset, |t| t.offset),
                                reason: "expected ',' or ']' in role list".into(),
                            });
                        }
                    }
                }
                Ok(SelectorExpr::Atom(Predicate::RoleIn(roles)))
            }
            _ => Err(OptikosError::InvalidSelector {
                offset: op_tok.offset,
                reason: format!("unsupported operator '{}' for role", op_tok.lexeme),
            }),
        }
    }

    fn parse_role_ident(&mut self) -> OptikosResult<Role> {
        let Some(tok) = self.next() else {
            return Err(OptikosError::InvalidSelector {
                offset: 0,
                reason: "expected Role identifier".into(),
            });
        };
        let name = match &tok.kind {
            TokenKind::Ident(s) | TokenKind::Str(s) => s,
            _ => {
                return Err(OptikosError::InvalidSelector {
                    offset: tok.offset,
                    reason: format!("expected Role identifier, found '{}'", tok.lexeme),
                });
            }
        };
        name.parse::<Role>().map_err(|_| OptikosError::InvalidSelector {
            offset: tok.offset,
            reason: format!("unknown Role '{name}'"),
        })
    }

    fn parse_string_op(&mut self) -> OptikosResult<StringOp> {
        let Some(tok) = self.next() else {
            return Err(OptikosError::InvalidSelector {
                offset: 0,
                reason: "expected string comparison operator".into(),
            });
        };
        match tok.kind {
            TokenKind::Eq => Ok(StringOp::EqIgnoreCase),
            TokenKind::EqEq => Ok(StringOp::EqExact),
            TokenKind::NotEq => Ok(StringOp::NotEq),
            TokenKind::Contains => Ok(StringOp::Contains),
            TokenKind::StartsWith => Ok(StringOp::StartsWith),
            TokenKind::EndsWith => Ok(StringOp::EndsWith),
            _ => Err(OptikosError::InvalidSelector {
                offset: tok.offset,
                reason: format!("invalid string operator '{}'", tok.lexeme),
            }),
        }
    }

    fn parse_string_literal(&mut self) -> OptikosResult<String> {
        let Some(tok) = self.next() else {
            return Err(OptikosError::InvalidSelector {
                offset: 0,
                reason: "expected string literal".into(),
            });
        };
        match &tok.kind {
            TokenKind::Str(s) | TokenKind::Ident(s) => Ok(s.clone()),
            _ => Err(OptikosError::InvalidSelector {
                offset: tok.offset,
                reason: format!("expected string value, found '{}'", tok.lexeme),
            }),
        }
    }

    fn parse_cap_predicate(&mut self, offset: usize) -> OptikosResult<SelectorExpr> {
        let negated = if matches!(self.peek().map(|t| &t.kind), Some(TokenKind::Bang)) {
            self.next();
            true
        } else {
            false
        };

        let Some(has_tok) = self.next() else {
            return Err(OptikosError::InvalidSelector {
                offset,
                reason: "expected 'has' or '!has' after 'cap'".into(),
            });
        };
        if !matches!(&has_tok.kind, TokenKind::Ident(s) if s.eq_ignore_ascii_case("has")) {
            return Err(OptikosError::InvalidSelector {
                offset: has_tok.offset,
                reason: format!("expected 'has', found '{}'", has_tok.lexeme),
            });
        }

        let flag_name = self.parse_string_literal()?;
        let cap = parse_capability_flag(&flag_name).ok_or_else(|| OptikosError::InvalidSelector {
            offset: has_tok.offset,
            reason: format!("unknown capability flag '{flag_name}'"),
        })?;

        if negated {
            Ok(SelectorExpr::Atom(Predicate::NotCapability(cap)))
        } else {
            Ok(SelectorExpr::Atom(Predicate::HasCapability(cap)))
        }
    }

    fn parse_bounds_predicate(&mut self, offset: usize) -> OptikosResult<SelectorExpr> {
        let Some(first_tok) = self.next() else {
            return Err(OptikosError::InvalidSelector {
                offset,
                reason: "expected 'is visible' or 'within(x,y,w,h)' after 'bounds'".into(),
            });
        };

        if matches!(&first_tok.kind, TokenKind::Ident(s) if s.eq_ignore_ascii_case("within")) {
            return self.parse_bounds_within(first_tok.offset);
        }

        if !matches!(&first_tok.kind, TokenKind::Ident(s) if s.eq_ignore_ascii_case("is")) {
            return Err(OptikosError::InvalidSelector {
                offset: first_tok.offset,
                reason: format!("expected 'is' or 'within', found '{}'", first_tok.lexeme),
            });
        }

        let target = self.parse_string_literal()?;
        if target.eq_ignore_ascii_case("visible") {
            Ok(SelectorExpr::Atom(Predicate::BoundsVisible))
        } else if target.eq_ignore_ascii_case("within") {
            self.parse_bounds_within(first_tok.offset)
        } else {
            Err(OptikosError::InvalidSelector {
                offset: first_tok.offset,
                reason: format!("unsupported bounds predicate '{target}'"),
            })
        }
    }

    fn parse_bounds_within(&mut self, offset: usize) -> OptikosResult<SelectorExpr> {
        let open = self.next();
        if !matches!(open.map(|t| &t.kind), Some(TokenKind::LParen)) {
            return Err(OptikosError::InvalidSelector {
                offset,
                reason: "expected '(' after 'within'".into(),
            });
        }

        let x = self.parse_i32_arg("x", offset)?;
        self.expect_comma(offset)?;
        let y = self.parse_i32_arg("y", offset)?;
        self.expect_comma(offset)?;
        let width = self.parse_u32_arg("width", offset)?;
        self.expect_comma(offset)?;
        let height = self.parse_u32_arg("height", offset)?;

        match self.next() {
            Some(t) if t.kind == TokenKind::RParen => Ok(SelectorExpr::Atom(
                Predicate::BoundsWithin {
                    x,
                    y,
                    width,
                    height,
                },
            )),
            other => Err(OptikosError::InvalidSelector {
                offset: other.map_or(offset, |t| t.offset),
                reason: "expected ')' after within(x,y,w,h)".into(),
            }),
        }
    }

    fn expect_comma(&mut self, offset: usize) -> OptikosResult<()> {
        match self.next() {
            Some(t) if t.kind == TokenKind::Comma => Ok(()),
            other => Err(OptikosError::InvalidSelector {
                offset: other.map_or(offset, |t| t.offset),
                reason: "expected ',' in within(x,y,w,h)".into(),
            }),
        }
    }

    fn parse_i32_arg(&mut self, label: &str, fallback_offset: usize) -> OptikosResult<i32> {
        let Some(tok) = self.next() else {
            return Err(OptikosError::InvalidSelector {
                offset: fallback_offset,
                reason: format!("expected integer '{label}' in within(x,y,w,h)"),
            });
        };
        tok.lexeme
            .parse::<i32>()
            .map_err(|_| OptikosError::InvalidSelector {
                offset: tok.offset,
                reason: format!("invalid integer '{label}' value '{}'", tok.lexeme),
            })
    }

    fn parse_u32_arg(&mut self, label: &str, fallback_offset: usize) -> OptikosResult<u32> {
        let Some(tok) = self.next() else {
            return Err(OptikosError::InvalidSelector {
                offset: fallback_offset,
                reason: format!("expected unsigned integer '{label}' in within(x,y,w,h)"),
            });
        };
        tok.lexeme
            .parse::<u32>()
            .map_err(|_| OptikosError::InvalidSelector {
                offset: tok.offset,
                reason: format!("invalid unsigned integer '{label}' value '{}'", tok.lexeme),
            })
    }
}

fn parse_capability_flag(name: &str) -> Option<Capabilities> {
    match name.trim().to_ascii_uppercase().as_str() {
        "CLICKABLE" => Some(Capabilities::CLICKABLE),
        "EDITABLE" => Some(Capabilities::EDITABLE),
        "TOGGLEABLE" => Some(Capabilities::TOGGLEABLE),
        "SELECTABLE" => Some(Capabilities::SELECTABLE),
        "EXPANDABLE" => Some(Capabilities::EXPANDABLE),
        "SCROLLABLE" => Some(Capabilities::SCROLLABLE),
        "FOCUSABLE" => Some(Capabilities::FOCUSABLE),
        "RANGE_VALUE" => Some(Capabilities::RANGE_VALUE),
        "VIRTUALIZED" => Some(Capabilities::VIRTUALIZED),
        "FOCUSED" => Some(Capabilities::FOCUSED),
        "SELECTED" => Some(Capabilities::SELECTED),
        "CHECKED" => Some(Capabilities::CHECKED),
        "INDETERMINATE" => Some(Capabilities::INDETERMINATE),
        "EXPANDED" => Some(Capabilities::EXPANDED),
        "DISABLED" => Some(Capabilities::DISABLED),
        "READONLY" => Some(Capabilities::READONLY),
        "PASSWORD" => Some(Capabilities::PASSWORD),
        "OFFSCREEN" => Some(Capabilities::OFFSCREEN),
        "OCCLUDED" => Some(Capabilities::OCCLUDED),
        "MODAL" => Some(Capabilities::MODAL),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::CaptureScope;

    #[test]
    fn parses_and_evaluates_structural_and_capability_selectors() {
        let mut snap = UiSnapshot::new(1, 1000, "windows", CaptureScope::ActiveWindow);
        let mut dialog = UiNode::new(Role::Dialog, Capabilities::MODAL);
        dialog.ref_id = 1;
        dialog.name = Some("Confirm Delete".into());

        let mut cancel_btn = UiNode::new(Role::Button, Capabilities::CLICKABLE);
        cancel_btn.ref_id = 2;
        cancel_btn.name = Some("Cancel".into());

        let mut ok_btn = UiNode::new(Role::Button, Capabilities::CLICKABLE);
        ok_btn.ref_id = 3;
        ok_btn.name = Some("Confirm".into());

        let mut disabled_btn =
            UiNode::new(Role::Button, Capabilities::CLICKABLE | Capabilities::DISABLED);
        disabled_btn.ref_id = 4;
        disabled_btn.name = Some("Confirm".into());

        dialog.children = vec![cancel_btn, ok_btn, disabled_btn];
        snap.roots.push(dialog);

        let query = SelectorQuery::parse(
            r#"role=Dialog >> role=Button && name~="Confirm" && cap has CLICKABLE && cap !has DISABLED"#,
        )
            .unwrap();
        let results = query.evaluate(&snap);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].ref_id, 3);
    }

    #[test]
    fn parses_and_evaluates_regex_and_bounds_within() {
        let mut snap = UiSnapshot::new(1, 1000, "windows", CaptureScope::ActiveWindow);
        let mut inside = UiNode::new(Role::Button, Capabilities::CLICKABLE);
        inside.ref_id = 1;
        inside.name = Some("Invoice #42".into());
        inside.bounds = Some(BoundingBox::from_physical(100, 100, 80, 40, 1.0));

        let mut outside = UiNode::new(Role::Button, Capabilities::CLICKABLE);
        outside.ref_id = 2;
        outside.name = Some("Invoice #99".into());
        outside.bounds = Some(BoundingBox::from_physical(500, 500, 80, 40, 1.0));

        snap.roots = vec![inside, outside];

        let query =
            SelectorQuery::parse(r#"role=Button && name /^Invoice #\d+$/ && bounds within(0, 0, 300, 300)"#)
                .unwrap();
        let results = query.evaluate(&snap);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].ref_id, 1);
    }

    #[test]
    fn parses_node_targets() {
        assert_eq!(NodeTarget::parse("@14").unwrap(), NodeTarget::RefId(14));
        assert_eq!(
            NodeTarget::parse("#a4f902c18e7b1104").unwrap(),
            NodeTarget::StableHash(0xa4f9_02c1_8e7b_1104)
        );
    }
}