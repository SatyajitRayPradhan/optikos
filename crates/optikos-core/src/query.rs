//! Declarative target addressing and selector query AST for `optikos-core`.
//!
//! Defines [`NodeTarget`] for dual-mode element addressing (`@ref`, `#stable_hash`, or
//! declarative query), [`StringOp`] string matching semantics, [`Predicate`] leaf
//! checks, the composable [`SelectorExpr`] AST, and [`PositionalFilter`] suffixes.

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

/// Maximum allowed character length for `/regex/` selector patterns to bound compilation
/// and matching cost.
pub const MAX_REGEX_PATTERN_LEN: usize = 256;

/// Dual-mode target address accepted by actions and subtree queries.
///
/// Supports ephemeral per-snapshot `@ref` handles, deterministic 64-bit `#stable_hash`
/// fingerprints, and declarative [`SelectorQuery`] expressions.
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
    /// Parses a target string starting with `@<u32>`, `#<hex_u64>`, or a [`SelectorQuery`]
    /// expression.
    ///
    /// Trims outer whitespace before dispatching on the leading sigil:
    /// - `@...`: Parses a base-10 `u32` into [`NodeTarget::RefId`].
    /// - `#...`: Parses a hexadecimal `u64` into [`NodeTarget::StableHash`].
    /// - Anything else: Delegates to [`SelectorQuery::parse`] and wraps the result in
    ///   [`NodeTarget::Query`].
    ///
    /// # Inputs
    /// - `input`: Raw target string slice to parse.
    ///
    /// # Returns
    /// - `Ok(NodeTarget)` on valid syntax.
    /// - `Err(OptikosError::InvalidSelector)` if an `@ref` or `#hash` value fails to parse,
    ///   or if selector parsing fails.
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

/// Formats a [`NodeTarget`] in canonical string form (`@<id>`, `#<16-hex-digits>`, or the
/// underlying [`SelectorQuery`] text).
///
/// # Inputs
/// - `&self`: The [`NodeTarget`] to format.
/// - `f`: Destination [`fmt::Formatter`].
///
/// # Returns
/// - `fmt::Result` propagated from writing to `f`.
impl fmt::Display for NodeTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RefId(id) => write!(f, "@{id}"),
            Self::StableHash(hash) => write!(f, "#{hash:016x}"),
            Self::Query(query) => write!(f, "{query}"),
        }
    }
}

/// String comparison operator supported in [`SelectorQuery`] predicates.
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
    /// Linear-time regular expression match (`/regex/`), capped at
    /// [`MAX_REGEX_PATTERN_LEN`] characters during parsing.
    Regex,
}

impl StringOp {
    /// Evaluates this string comparison operator against `candidate` and `pattern`.
    ///
    /// Uses ASCII case-folding (`eq_ignore_ascii_case` / `to_ascii_lowercase`) for
    /// case-insensitive variants. For [`StringOp::Regex`], compiles `pattern` via
    /// `regex::Regex::new` and returns `false` if compilation fails.
    ///
    /// # Inputs
    /// - `&self`: The [`StringOp`] operator to apply.
    /// - `candidate`: Field value extracted from a [`UiNode`].
    /// - `pattern`: Target string or regular expression pattern.
    ///
    /// # Returns
    /// - `true` if `candidate` matches `pattern` under this operator; `false` otherwise.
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

/// Atomic node predicate leaf in the [`SelectorExpr`] AST.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Predicate {
    /// Matches nodes whose `role` equals the specified [`Role`].
    RoleEq(Role),
    /// Matches nodes whose `role` does not equal the specified [`Role`].
    RoleNotEq(Role),
    /// Matches nodes whose `role` is contained in the given list.
    RoleIn(Vec<Role>),
    /// Matches `node.name` using the specified [`StringOp`] and pattern.
    Name(StringOp, String),
    /// Matches `node.value` (excluding password/redacted values) using [`StringOp`].
    Value(StringOp, String),
    /// Matches `node.description` using the specified [`StringOp`] and pattern.
    Description(StringOp, String),
    /// Matches `node.automation_id()` using the specified [`StringOp`] and pattern.
    AutomationId(StringOp, String),
    /// Matches nodes containing all bits in the specified [`Capabilities`] mask.
    HasCapability(Capabilities),
    /// Matches nodes lacking the specified [`Capabilities`] mask.
    NotCapability(Capabilities),
    /// Matches unobscured nodes with non-empty physical bounds.
    BoundsVisible,
    /// Matches nodes whose physical bounds lie completely inside the given rectangle.
    BoundsWithin {
        /// Left edge of the enclosing region in physical pixels.
        x: i32,
        /// Top edge of the enclosing region in physical pixels.
        y: i32,
        /// Width of the enclosing region in physical pixels.
        width: u32,
        /// Height of the enclosing region in physical pixels.
        height: u32,
    },
}

impl Predicate {
    /// Evaluates this atomic [`Predicate`] against a single [`UiNode`].
    ///
    /// Returns `false` for [`Predicate::Value`] whenever [`Capabilities::PASSWORD`] is set
    /// or the text equals [`REDACTED_VALUE`] so credential values cannot be probed via
    /// selectors. Numeric ranges and toggle states are formatted to strings before applying
    /// [`StringOp::matches`].
    ///
    /// # Inputs
    /// - `&self`: The [`Predicate`] to test.
    /// - `node`: Borrowed [`UiNode`] to evaluate.
    ///
    /// # Returns
    /// - `true` if `node` satisfies this predicate; `false` otherwise.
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

/// Composable boolean and structural selector AST evaluated over snapshot trees.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum SelectorExpr {
    /// Leaf [`Predicate`] evaluated directly on a node.
    Atom(Predicate),
    /// Logical negation (`!expr`).
    Not(Box<SelectorExpr>),
    /// Logical conjunction (`left && right`).
    And(Box<SelectorExpr>, Box<SelectorExpr>),
    /// Logical disjunction (`left || right`).
    Or(Box<SelectorExpr>, Box<SelectorExpr>),
    /// Descendant combinator (`ancestor >> descendant`).
    Descendant(Box<SelectorExpr>, Box<SelectorExpr>),
    /// Direct-child combinator (`parent > direct_child`).
    Child(Box<SelectorExpr>, Box<SelectorExpr>),
}

/// Positional or ordinal filter suffix applied after matching nodes are collected
/// (`:first`, `:last`, `:nth(k)`, `:limit(n)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PositionalFilter {
    /// Retain only the first matched node (`:first`).
    First,
    /// Retain only the last matched node (`:last`).
    Last,
    /// Retain only the zero-based `k`-th matched node (`:nth(k)`).
    Nth(usize),
    /// Truncate matched nodes to at most `n` entries (`:limit(n)`).
    Limit(usize),
}

/// Compiled declarative selector query pairing the original expression text with its
/// parsed [`SelectorExpr`] AST and optional [`PositionalFilter`] suffix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectorQuery {
    /// Original trimmed selector DSL string preserved for display and diagnostics.
    pub raw: String,
    /// Parsed boolean and structural selector expression tree.
    pub expr: SelectorExpr,
    /// Optional trailing ordinal/slice modifier (`:first`, `:last`, `:nth(k)`,
    /// `:limit(n)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub positional: Option<PositionalFilter>,
}

impl SelectorQuery {
    /// Parses a selector DSL string into a validated [`SelectorQuery`].
    ///
    /// Trims outer whitespace, rejects empty inputs, extracts any trailing
    /// [`PositionalFilter`] suffix via [`extract_positional_suffix`], tokenizes the body,
    /// parses a top-level expression via `Parser::parse_or`, and ensures no trailing tokens
    /// remain.
    ///
    /// # Inputs
    /// - `input`: Raw selector DSL string slice.
    ///
    /// # Returns
    /// - `Ok(SelectorQuery)` on valid syntax.
    /// - `Err(OptikosError::InvalidSelector)` if the input is empty, contains an invalid
    ///   positional suffix, fails lexing/parsing, or has unexpected trailing tokens.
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

    /// Evaluates this selector against a captured [`UiSnapshot`] in depth-first pre-order,
    /// returning all matching node references after applying any [`PositionalFilter`].
    ///
    /// Walks each root via [`eval_recursive`] while maintaining the active ancestor stack
    /// for child (`>`) and descendant (`>>`) combinators, then applies `:first`, `:last`,
    /// `:nth(k)`, or `:limit(n)` if configured.
    ///
    /// # Inputs
    /// - `&self`: The compiled [`SelectorQuery`].
    /// - `snapshot`: Borrowed [`UiSnapshot`] to search.
    ///
    /// # Returns
    /// - A `Vec<&'a UiNode>` containing matching nodes in pre-order (possibly empty).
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

/// Parses a [`SelectorQuery`] from a string slice by delegating to
/// [`SelectorQuery::parse`].
///
/// # Inputs
/// - `s`: Raw selector DSL string slice.
///
/// # Returns
/// - `Ok(SelectorQuery)` on valid syntax, or `Err(OptikosError)` on parse failure.
impl FromStr for SelectorQuery {
    type Err = OptikosError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

/// Formats a [`SelectorQuery`] using its preserved `raw` DSL string.
///
/// # Inputs
/// - `&self`: The [`SelectorQuery`] to format.
/// - `f`: Destination [`fmt::Formatter`].
///
/// # Returns
/// - `fmt::Result` propagated from writing `self.raw`.
impl fmt::Display for SelectorQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.raw)
    }
}

/// Recursively traverses a [`UiNode`] subtree in pre-order, appending references to nodes
/// that satisfy `expr` into `out`.
///
/// Tests `node` against `expr` using the current `ancestors` stack before pushing `node`
/// and descending into its children, popping `node` afterward so sibling traversals see
/// the correct ancestor chain.
///
/// # Inputs
/// - `node`: Current [`UiNode`] being visited.
/// - `expr`: Compiled [`SelectorExpr`] to evaluate.
/// - `ancestors`: Mutable stack of ancestor node references ordered from root to parent.
/// - `out`: Destination vector accumulating matching node references.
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

/// Evaluates a [`SelectorExpr`] against `node` given its enclosing `ancestors` stack.
///
/// Recursively handles:
/// - `Atom(pred)`: Delegates directly to [`Predicate::matches`].
/// - `Not` / `And` / `Or`: Standard short-circuiting boolean combinators.
/// - `Child(parent_expr, child_expr)`: Requires `node` to match `child_expr` and its
///   immediate parent (`ancestors.last()`) to match `parent_expr`.
/// - `Descendant(anc_expr, desc_expr)`: Requires `node` to match `desc_expr` and at least
///   one ancestor in `ancestors` to match `anc_expr` against its own prefix slice.
///
/// # Inputs
/// - `node`: Candidate [`UiNode`] to test.
/// - `expr`: Selector AST node to evaluate.
/// - `ancestors`: Slice of ancestor node references ordered from root to immediate parent.
///
/// # Returns
/// - `true` if `node` satisfies `expr` under `ancestors`; `false` otherwise.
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

/// Splits an optional trailing positional modifier (`:first`, `:last`, `:nth(k)`, or
/// `:limit(n)`) from the selector expression body.
///
/// Scans `input` while tracking double-quoted strings, `/regex/` literals, and backslash
/// escapes so colons inside literals are ignored. Only the final unquoted `:` is treated
/// as the modifier delimiter.
///
/// # Inputs
/// - `input`: Trimmed selector DSL string.
///
/// # Returns
/// - `Ok((body, Some(filter)))` when a valid positional modifier is found.
/// - `Ok((input, None))` when no unquoted `:` appears.
/// - `Err(OptikosError::InvalidSelector)` if the suffix is unrecognized or its numeric
///   argument fails to parse as `usize`.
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

/// Lexical token categories produced by the selector query tokenizer.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TokenKind {
    /// Unquoted identifier (field name, role name, capability flag, or keyword).
    Ident(String),
    /// Double-quoted string literal payload (unescaped).
    Str(String),
    /// Slash-delimited regular expression literal payload (`/pattern/`).
    Regex(String),
    /// Left parenthesis `(`.
    LParen,
    /// Right parenthesis `)`.
    RParen,
    /// Left square bracket `[`.
    LBracket,
    /// Right square bracket `]`.
    RBracket,
    /// Comma separator `,`.
    Comma,
    /// Logical negation operator `!`.
    Bang,
    /// Logical AND operator `&&`.
    AndAnd,
    /// Logical OR operator `||`.
    OrOr,
    /// Descendant combinator `>>`.
    Descendant,
    /// Direct-child combinator `>`.
    Child,
    /// Case-insensitive equality operator `=`.
    Eq,
    /// Case-sensitive exact equality operator `==`.
    EqEq,
    /// Case-insensitive inequality operator `!=`.
    NotEq,
    /// Case-insensitive substring containment operator `~=`.
    Contains,
    /// Case-insensitive prefix match operator `^=`.
    StartsWith,
    /// Case-insensitive suffix match operator `$=`.
    EndsWith,
}

/// Single lexical token carrying its parsed [`TokenKind`], source text, and starting
/// byte offset for error reporting.
#[derive(Debug, Clone)]
struct Token {
    /// Classified token kind and optional literal value.
    kind: TokenKind,
    /// Original slice text matched for this token.
    lexeme: String,
    /// Starting byte offset within the selector body string.
    offset: usize,
}

/// Lexes a selector query body (with any positional suffix already stripped) into a flat
/// sequence of [`Token`] values.
///
/// Recognizes and validates:
/// - **Quoted string literals (`"..."`)**: Supports backslash escapes and emits
///   [`TokenKind::Str`]. Rejects unterminated strings.
/// - **Regex literals (`/.../`)**: Preserves escapes except `\/`, enforces
///   [`MAX_REGEX_PATTERN_LEN`], pre-validates compilation via `regex::Regex::new`, and
///   emits [`TokenKind::Regex`].
/// - **Two-character operators**: `&&`, `||`, `>>`, `==`, `!=`, `~=`, `^=`, `$=`.
/// - **Single-character punctuation/operators**: `(`, `)`, `[`, `]`, `,`, `!`, `>`, `=`.
/// - **Identifiers**: Runs of ASCII alphanumeric characters, `_`, or `-`.
///
/// Skips ASCII whitespace between tokens and records the starting byte offset on every
/// emitted token for accurate error diagnostics.
///
/// # Inputs
/// - `input`: Selector expression body string slice to tokenize.
///
/// # Returns
/// - `Ok(Vec<Token>)` containing all parsed tokens in source order.
/// - `Err(OptikosError::InvalidSelector)` for unterminated strings/regexes, oversized or
///   invalid regex patterns, or unexpected characters.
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

/// Recursive-descent parser turning a slice of [`Token`] values into a [`SelectorExpr`]
/// AST.
///
/// Maintains a read cursor (`pos`) over the borrowed token slice and implements operator
/// precedence across logical OR (`||`), logical AND (`&&`), structural combinators
/// (`>>`, `>`), unary negation (`!`), and primary predicates.
struct Parser<'a> {
    /// Borrowed token slice produced by [`tokenize`].
    tokens: &'a [Token],
    /// Current zero-based cursor index into `tokens`.
    pos: usize,
}

impl<'a> Parser<'a> {
    /// Creates a new [`Parser`] positioned at the beginning of `tokens`.
    ///
    /// # Inputs
    /// - `tokens`: Borrowed slice of [`Token`] values to parse.
    ///
    /// # Returns
    /// - A [`Parser`] with `pos` initialized to `0`.
    fn new(tokens: &'a [Token]) -> Self {
        Self { tokens, pos: 0 }
    }

    /// Returns the next unconsumed [`Token`] without advancing the parser cursor.
    ///
    /// # Inputs
    /// - `&self`: The [`Parser`] instance.
    ///
    /// # Returns
    /// - `Some(&'a Token)` if tokens remain; `None` at end of input.
    fn peek(&self) -> Option<&'a Token> {
        self.tokens.get(self.pos)
    }

    /// Consumes and returns the current [`Token`], advancing the parser cursor by one.
    ///
    /// Leaves `pos` unchanged when already at end of input.
    ///
    /// # Inputs
    /// - `&mut self`: The [`Parser`] instance.
    ///
    /// # Returns
    /// - `Some(&'a Token)` for the consumed token, or `None` at end of input.
    fn next(&mut self) -> Option<&'a Token> {
        let tok = self.tokens.get(self.pos);
        if tok.is_some() {
            self.pos += 1;
        }
        tok
    }

    /// Parses a left-associative disjunction expression (`expr || expr`).
    ///
    /// Serves as the lowest-precedence entry point for the selector grammar, delegating each
    /// operand to `parse_and` and folding consecutive `||` operators into
    /// [`SelectorExpr::Or`].
    ///
    /// # Inputs
    /// - `&mut self`: The [`Parser`] instance.
    ///
    /// # Returns
    /// - `Ok(SelectorExpr)` representing the parsed disjunction (or a single inner expression
    ///   when no `||` is present).
    /// - `Err(OptikosError::InvalidSelector)` if parsing any operand fails.
    fn parse_or(&mut self) -> OptikosResult<SelectorExpr> {
        let mut lhs = self.parse_and()?;
        while matches!(self.peek().map(|t| &t.kind), Some(TokenKind::OrOr)) {
            self.next();
            let rhs = self.parse_and()?;
            lhs = SelectorExpr::Or(Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    /// Parses a left-associative conjunction expression (`expr && expr`).
    ///
    /// Sits immediately above `parse_or` in precedence, delegating each operand to
    /// [`Parser::parse_structural`] and folding consecutive `&&` operators into
    /// [`SelectorExpr::And`].
    ///
    /// # Inputs
    /// - `&mut self`: The [`Parser`] instance.
    ///
    /// # Returns
    /// - `Ok(SelectorExpr)` representing the parsed conjunction (or a single inner expression
    ///   when no `&&` is present).
    /// - `Err(OptikosError::InvalidSelector)` if parsing any operand fails.
    fn parse_and(&mut self) -> OptikosResult<SelectorExpr> {
        let mut lhs = self.parse_structural()?;
        while matches!(self.peek().map(|t| &t.kind), Some(TokenKind::AndAnd)) {
            self.next();
            let rhs = self.parse_structural()?;
            lhs = SelectorExpr::And(Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    /// Parses left-associative structural combinators (`ancestor >> descendant` and
    /// `parent > child`).
    ///
    /// Delegates each operand to [`Parser::parse_unary`] and folds consecutive `>>` or `>`
    /// tokens into [`SelectorExpr::Descendant`] or [`SelectorExpr::Child`] nodes.
    ///
    /// # Inputs
    /// - `&mut self`: The [`Parser`] instance.
    ///
    /// # Returns
    /// - `Ok(SelectorExpr)` representing the parsed combinator chain (or a single unary
    ///   expression when no combinator is present).
    /// - `Err(OptikosError::InvalidSelector)` if parsing any operand fails.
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

    /// Parses a unary negation expression (`!expr`) or falls through to
    /// [`Parser::parse_primary`].
    ///
    /// Supports chained negations recursively (for example, `!!role=Button`).
    ///
    /// # Inputs
    /// - `&mut self`: The [`Parser`] instance.
    ///
    /// # Returns
    /// - `Ok(SelectorExpr)` wrapping the negated expression in [`SelectorExpr::Not`] or the
    ///   parsed primary expression.
    /// - `Err(OptikosError::InvalidSelector)` if parsing the inner expression fails.
    fn parse_unary(&mut self) -> OptikosResult<SelectorExpr> {
        if matches!(self.peek().map(|t| &t.kind), Some(TokenKind::Bang)) {
            self.next();
            let inner = self.parse_unary()?;
            return Ok(SelectorExpr::Not(Box::new(inner)));
        }
        self.parse_primary()
    }

    /// Parses either a parenthesized sub-expression or an atomic field predicate.
    ///
    /// When the next token is `(`, recursively parses a full disjunction via `parse_or` and
    /// requires a matching `)`. Otherwise expects an identifier field name (matched
    /// case-insensitively): `role`, `name`, `value`, `description`, `id`, `cap`, or `bounds`.
    ///
    /// # Inputs
    /// - `&mut self`: The [`Parser`] instance.
    ///
    /// # Returns
    /// - `Ok(SelectorExpr)` for the parsed sub-expression or [`SelectorExpr::Atom`].
    /// - `Err(OptikosError::InvalidSelector)` on unexpected EOF, missing `)`, non-identifier
    ///   tokens, or unknown predicate field names.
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

    /// Parses a string matching operator and pattern pair, or a standalone `/regex/` literal.
    ///
    /// If the next token is already [`TokenKind::Regex`], consumes it directly and returns
    /// `(StringOp::Regex, pattern)`. Otherwise delegates to [`Parser::parse_string_op`]
    /// followed by [`Parser::parse_string_literal`].
    ///
    /// # Inputs
    /// - `&mut self`: The [`Parser`] instance.
    ///
    /// # Returns
    /// - `Ok((StringOp, String))` containing the comparison operator and pattern value.
    /// - `Err(OptikosError::InvalidSelector)` if either the operator or literal is missing or
    ///   invalid.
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

    /// Parses a `role` predicate supporting `=`, `!=`, and `in [Role1, Role2, ...]`.
    ///
    /// Matches the `in` keyword case-insensitively and requires bracketed comma-separated
    /// role identifiers parsed via [`Parser::parse_role_ident`].
    ///
    /// # Inputs
    /// - `&mut self`: The [`Parser`] instance.
    /// - `offset`: Starting byte offset of the `role` token for error reporting.
    ///
    /// # Returns
    /// - `Ok(SelectorExpr)` wrapping [`Predicate::RoleEq`], [`Predicate::RoleNotEq`], or
    ///   [`Predicate::RoleIn`].
    /// - `Err(OptikosError::InvalidSelector)` if the operator, list delimiters, or role names
    ///   are missing or invalid.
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

    /// Consumes the next identifier or string literal token and parses it into a canonical
    /// [`Role`].
    ///
    /// # Inputs
    /// - `&mut self`: The [`Parser`] instance.
    ///
    /// # Returns
    /// - `Ok(Role)` when the token parses successfully via `str::parse::<Role>`.
    /// - `Err(OptikosError::InvalidSelector)` on EOF, non-identifier/non-string tokens, or
    ///   unrecognized role names.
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

    /// Consumes the next token and maps it to a [`StringOp`] comparison variant.
    ///
    /// Accepts `=` (`EqIgnoreCase`), `==` (`EqExact`), `!=` (`NotEq`), `~=` (`Contains`),
    /// `^=` (`StartsWith`), and `$=` (`EndsWith`).
    ///
    /// # Inputs
    /// - `&mut self`: The [`Parser`] instance.
    ///
    /// # Returns
    /// - `Ok(StringOp)` for a supported comparison operator.
    /// - `Err(OptikosError::InvalidSelector)` on EOF or any unsupported token.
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

    /// Consumes the next quoted string or unquoted identifier token and returns its text
    /// value.
    ///
    /// # Inputs
    /// - `&mut self`: The [`Parser`] instance.
    ///
    /// # Returns
    /// - `Ok(String)` containing the cloned literal or identifier text.
    /// - `Err(OptikosError::InvalidSelector)` on EOF or any other token kind.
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

    /// Parses a capability predicate in the form `cap has <FLAG>` or `cap !has <FLAG>`.
    ///
    /// Consumes an optional leading `!` to negate the check, requires the `has` keyword
    /// (case-insensitive), reads the flag name via [`Parser::parse_string_literal`], and
    /// resolves it through [`parse_capability_flag`].
    ///
    /// # Inputs
    /// - `&mut self`: The [`Parser`] instance.
    /// - `offset`: Starting byte offset of the `cap` token for error reporting.
    ///
    /// # Returns
    /// - `Ok(SelectorExpr)` wrapping [`Predicate::HasCapability`] or
    ///   [`Predicate::NotCapability`].
    /// - `Err(OptikosError::InvalidSelector)` if `has` is missing, the flag name is absent, or
    ///   the flag name is unrecognized.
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

    /// Parses a geometry predicate following the `bounds` field keyword.
    ///
    /// Accepts `bounds is visible`, `bounds is within(x, y, w, h)`, or the shorthand
    /// `bounds within(x, y, w, h)`. Keywords are matched case-insensitively.
    ///
    /// # Inputs
    /// - `&mut self`: The [`Parser`] instance.
    /// - `offset`: Starting byte offset of the `bounds` token for error reporting.
    ///
    /// # Returns
    /// - `Ok(SelectorExpr)` wrapping [`Predicate::BoundsVisible`] or
    ///   [`Predicate::BoundsWithin`].
    /// - `Err(OptikosError::InvalidSelector)` if the sub-predicate keyword is missing or
    ///   unsupported, or if parsing `within(...)` fails.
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

    /// Parses the parenthesized argument list `(x, y, width, height)` for a `bounds within`
    /// predicate.
    ///
    /// Requires an opening `(`, signed `i32` coordinates `x` and `y`, unsigned `u32`
    /// dimensions `width` and `height` separated by commas, and a closing `)`.
    ///
    /// # Inputs
    /// - `&mut self`: The [`Parser`] instance.
    /// - `offset`: Byte offset used for fallback error reporting.
    ///
    /// # Returns
    /// - `Ok(SelectorExpr)` wrapping [`Predicate::BoundsWithin`].
    /// - `Err(OptikosError::InvalidSelector)` if delimiters, commas, or numeric arguments are
    ///   missing or invalid.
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

    /// Consumes a single comma token (`,`) inside a `within(x, y, w, h)` argument list.
    ///
    /// # Inputs
    /// - `&mut self`: The [`Parser`] instance.
    /// - `offset`: Fallback byte offset if end of input is reached unexpectedly.
    ///
    /// # Returns
    /// - `Ok(())` when the next token is [`TokenKind::Comma`].
    /// - `Err(OptikosError::InvalidSelector)` otherwise.
    fn expect_comma(&mut self, offset: usize) -> OptikosResult<()> {
        match self.next() {
            Some(t) if t.kind == TokenKind::Comma => Ok(()),
            other => Err(OptikosError::InvalidSelector {
                offset: other.map_or(offset, |t| t.offset),
                reason: "expected ',' in within(x,y,w,h)".into(),
            }),
        }
    }

    /// Consumes the next token and parses its lexeme as a signed 32-bit integer (`i32`).
    ///
    /// Used for the `x` and `y` coordinates of `within(x, y, w, h)`, supporting negative
    /// multi-monitor virtual-desktop coordinates.
    ///
    /// # Inputs
    /// - `&mut self`: The [`Parser`] instance.
    /// - `label`: Parameter name (for example, `"x"` or `"y"`) included in error messages.
    /// - `fallback_offset`: Byte offset reported when end of input is reached unexpectedly.
    ///
    /// # Returns
    /// - `Ok(i32)` on a valid signed integer token.
    /// - `Err(OptikosError::InvalidSelector)` on EOF or parse failure.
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

    /// Consumes the next token and parses its lexeme as an unsigned 32-bit integer (`u32`).
    ///
    /// Used for the `width` and `height` dimensions of `within(x, y, w, h)`.
    ///
    /// # Inputs
    /// - `&mut self`: The [`Parser`] instance.
    /// - `label`: Parameter name (for example, `"width"` or `"height"`) included in error
    ///   messages.
    /// - `fallback_offset`: Byte offset reported when end of input is reached unexpectedly.
    ///
    /// # Returns
    /// - `Ok(u32)` on a valid unsigned integer token.
    /// - `Err(OptikosError::InvalidSelector)` on EOF or parse failure.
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

/// Maps a capability flag name (trimmed and matched ASCII case-insensitively) to its
/// corresponding [`Capabilities`] bitflag constant.
///
/// Supports `CLICKABLE`, `EDITABLE`, `TOGGLEABLE`, `SELECTABLE`, `EXPANDABLE`,
/// `SCROLLABLE`, `FOCUSABLE`, `RANGE_VALUE`, `VIRTUALIZED`, `FOCUSED`, `SELECTED`,
/// `CHECKED`, `INDETERMINATE`, `EXPANDED`, `DISABLED`, `READONLY`, `PASSWORD`,
/// `OFFSCREEN`, `OCCLUDED`, and `MODAL`.
///
/// # Inputs
/// - `name`: Raw flag identifier string from a selector query.
///
/// # Returns
/// - `Some(Capabilities)` for a known flag name, or `None` if unrecognized.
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

/// Unit tests verifying [`SelectorQuery`] parsing and evaluation (structural
/// combinators, capability filters, regex literals, `bounds within(...)`) and
/// [`NodeTarget::parse`].
#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::CaptureScope;

    /// Verifies descendant (`>>`), name containment (`~=`), and positive/negated capability
    /// (`cap has` / `cap !has`) predicates in a single [`SelectorQuery`].
    ///
    /// Builds a `Dialog` containing a `"Cancel"` button (`ref_id = 2`), an enabled
    /// `"Confirm"` button (`ref_id = 3`), and a disabled `"Confirm"` button (`ref_id = 4`),
    /// then asserts the selector matches only `ref_id = 3`.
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

    /// Verifies `/regex/` name matching combined with `bounds within(x, y, w, h)` filtering.
    ///
    /// Creates two buttons matching `/^Invoice #\d+$/`—one inside `(0, 0, 300, 300)`
    /// (`ref_id = 1`) and one outside at `(500, 500)` (`ref_id = 2`)—and asserts only
    /// `ref_id = 1` is returned.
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

    /// Verifies [`NodeTarget::parse`] decodes ephemeral `@ref` handles and 64-bit hex
    /// `#stable_hash` fingerprints into their corresponding enum variants.
    #[test]
    fn parses_node_targets() {
        assert_eq!(NodeTarget::parse("@14").unwrap(), NodeTarget::RefId(14));
        assert_eq!(
            NodeTarget::parse("#a4f902c18e7b1104").unwrap(),
            NodeTarget::StableHash(0xa4f9_02c1_8e7b_1104)
        );
    }
}