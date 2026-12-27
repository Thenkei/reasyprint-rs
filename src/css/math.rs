//! CSS math functions: `calc()`, `min()`, `max()` and `clamp()`
//! (CSS Values and Units 4, section 10).
//!
//! An expression is evaluated at computed-value time, when font-relative
//! units are known. Its result is a plain number, a length, a percentage, or
//! a sum of a length and a percentage that only layout can resolve
//! ([`Len::Calc`]). Anything else is a type error and invalidates the
//! declaration, as the specification requires.
//!
//! `min()`, `max()` and `clamp()` comparing a percentage with a length, as in
//! `min(100%, 120mm)`, cannot be decided before layout knows what the
//! percentage refers to. Such an expression is kept symbolic: its steps are
//! interned, in postfix order, in a per-render table and the computed value
//! is a [`Len::Expr`] handle to them, resolved against the percentage basis
//! by [`resolve`]. Everything that can be decided early still folds to a
//! plain value, so the common case never touches the table.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;

use super::syntax::Tok;
use super::values::{self, Units};
use crate::style::Len;

/// Nesting allowed inside one expression. The tokenizer already bounds the
/// depth by the input; this keeps the evaluator's own recursion shallow.
const MAX_DEPTH: u32 = 32;

/// The value of a math function.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Math {
    Number(f32),
    /// [`Len::Abs`], [`Len::Pct`] or [`Len::Calc`]; never `auto`.
    Length(Len),
}

pub fn is_math_function(name: &str) -> bool {
    matches!(name, "calc" | "min" | "max" | "clamp")
}

/// Evaluates a math function token. Returns `None` when `tok` is not a math
/// function or when the expression is invalid.
pub fn evaluate(tok: &Tok, units: Units) -> Option<Math> {
    let value = compute(tok, units)?;
    if let Some(ops) = value.symbolic {
        return Some(Math::Length(Len::Expr(intern(ops))));
    }
    Some(match value.kind {
        Kind::Number => Math::Number(value.abs),
        Kind::Length => Math::Length(Len::Abs(value.abs)),
        Kind::Percentage => Math::Length(Len::Pct(value.pct)),
        Kind::Mixed => Math::Length(Len::Calc {
            abs: value.abs,
            pct: value.pct,
        }),
    })
}

/// Evaluates a math function token without interning a symbolic result.
fn compute(tok: &Tok, units: Units) -> Option<Value> {
    let Tok::Function(name, args) = tok else {
        return None;
    };
    if !is_math_function(name) {
        return None;
    }
    let value = function(name, args, units, 0)?;
    value.is_finite().then_some(value)
}

fn contains_math(value: &[Tok]) -> bool {
    value.iter().any(|tok| match tok {
        Tok::Function(name, args) => is_math_function(name) || contains_math(args),
        Tok::Block(_, inner) => contains_math(inner),
        _ => false,
    })
}

/// Replaces every math function in `value` by the plain token it computes
/// to, so that property parsers need not know about math functions: a
/// number, a length in points or a percentage. A sum of a length and a
/// percentage has no plain token and stays in place for
/// [`values::length_pct`] to turn into a [`Len::Calc`].
///
/// With `non_negative`, results are clamped at zero: a math function is
/// never out of range, it is clamped to the range the property allows
/// (CSS Values 4, section 10.12).
///
/// Returns `None` when an expression is invalid. Borrows `value` when it
/// holds no math function, which is the common case.
pub fn fold(value: &[Tok], units: Units, non_negative: bool) -> Option<Cow<'_, [Tok]>> {
    if !contains_math(value) {
        return Some(Cow::Borrowed(value));
    }
    fold_tokens(value, units, non_negative).map(Cow::Owned)
}

fn fold_tokens(value: &[Tok], units: Units, non_negative: bool) -> Option<Vec<Tok>> {
    let clamp = |v: f32| if non_negative { v.max(0.0) } else { v };
    let mut out = Vec::with_capacity(value.len());
    for tok in value {
        match tok {
            Tok::Function(name, _) if is_math_function(name) => {
                let value = compute(tok, units)?;
                out.push(match value.kind {
                    _ if value.symbolic.is_some() => {
                        if non_negative {
                            // Only layout can tell whether it is negative:
                            // `max(EXPR, 0pt)` clamps it there.
                            Tok::Function(
                                "max".into(),
                                vec![tok.clone(), Tok::Comma, Tok::Dimension(0.0, "pt".into())],
                            )
                        } else {
                            tok.clone()
                        }
                    }
                    Kind::Number => Tok::Number(clamp(value.abs)),
                    Kind::Length => Tok::Dimension(clamp(value.abs), "pt".into()),
                    Kind::Percentage => Tok::Percentage(clamp(value.pct) * 100.0),
                    // A length-percentage sum: `values::length_pct` makes a
                    // `Len::Calc` of it.
                    Kind::Mixed => tok.clone(),
                });
            }
            Tok::Function(name, args) => {
                out.push(Tok::Function(
                    name.clone(),
                    fold_tokens(args, units, non_negative)?,
                ));
            }
            Tok::Block(open, inner) => {
                out.push(Tok::Block(*open, fold_tokens(inner, units, non_negative)?));
            }
            other => out.push(other.clone()),
        }
    }
    Some(out)
}

/// The type of a value in an expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Number,
    Length,
    Percentage,
    /// A sum of a length and a percentage.
    Mixed,
}

/// `abs + pct × base`, or the `symbolic` expression when it is set. A number
/// is stored in `abs`.
#[derive(Clone, Debug)]
struct Value {
    kind: Kind,
    abs: f32,
    /// Percentage as a fraction.
    pct: f32,
    /// A comparison only layout can decide, in postfix order. The value is
    /// then a length-percentage ([`Kind::Mixed`]) and `abs` and `pct` are
    /// unused.
    symbolic: Option<Vec<Op>>,
}

impl Value {
    fn number(v: f32) -> Value {
        Value {
            kind: Kind::Number,
            abs: v,
            pct: 0.0,
            symbolic: None,
        }
    }

    fn length(v: f32) -> Value {
        Value {
            kind: Kind::Length,
            abs: v,
            pct: 0.0,
            symbolic: None,
        }
    }

    fn percentage(fraction: f32) -> Value {
        Value {
            kind: Kind::Percentage,
            abs: 0.0,
            pct: fraction,
            symbolic: None,
        }
    }

    fn symbolic(ops: Vec<Op>) -> Value {
        Value {
            kind: Kind::Mixed,
            abs: 0.0,
            pct: 0.0,
            symbolic: Some(ops),
        }
    }

    /// The steps that compute this value, in postfix order.
    fn into_ops(self) -> Vec<Op> {
        self.symbolic.unwrap_or_else(|| {
            vec![Op::Linear {
                abs: self.abs,
                pct: self.pct,
            }]
        })
    }

    fn is_finite(&self) -> bool {
        match &self.symbolic {
            Some(ops) => ops.iter().all(|op| match *op {
                Op::Linear { abs, pct } => abs.is_finite() && pct.is_finite(),
                Op::Scale(factor) => factor.is_finite(),
                Op::Add | Op::Min(_) | Op::Max(_) => true,
            }),
            None => self.abs.is_finite() && self.pct.is_finite(),
        }
    }

    /// Addition (`sign` 1) or subtraction (`sign` -1): both sides must be
    /// numbers, or both must be lengths or percentages.
    fn add(self, other: Value, sign: f32) -> Option<Value> {
        let kind = match (self.kind, other.kind) {
            (Kind::Number, Kind::Number) => Kind::Number,
            (Kind::Number, _) | (_, Kind::Number) => return None,
            (a, b) if a == b => a,
            _ => Kind::Mixed,
        };
        if self.symbolic.is_some() || other.symbolic.is_some() {
            let mut ops = self.into_ops();
            ops.extend(other.scale(sign).into_ops());
            ops.push(Op::Add);
            return Some(Value::symbolic(ops));
        }
        Some(Value {
            kind,
            abs: self.abs + sign * other.abs,
            pct: self.pct + sign * other.pct,
            symbolic: None,
        })
    }

    fn scale(self, factor: f32) -> Value {
        match self.symbolic {
            Some(_) if factor == 1.0 => self,
            Some(mut ops) => {
                ops.push(Op::Scale(factor));
                Value::symbolic(ops)
            }
            None => Value {
                kind: self.kind,
                abs: self.abs * factor,
                pct: self.pct * factor,
                symbolic: None,
            },
        }
    }

    /// At least one side of a product must be a number.
    fn multiply(self, other: Value) -> Option<Value> {
        match (self.kind, other.kind) {
            (Kind::Number, _) => Some(other.scale(self.abs)),
            (_, Kind::Number) => Some(self.scale(other.abs)),
            _ => None,
        }
    }

    /// The divisor must be a non-zero number.
    fn divide(self, other: Value) -> Option<Value> {
        if other.kind == Kind::Number && other.abs != 0.0 {
            Some(self.scale(1.0 / other.abs))
        } else {
            None
        }
    }
}

fn function(name: &str, args: &[Tok], units: Units, depth: u32) -> Option<Value> {
    if depth > MAX_DEPTH {
        return None;
    }
    match name {
        "calc" => sum(args, units, depth + 1),
        "min" | "max" => {
            let values = arguments(args, units, depth)?;
            extreme(values, name == "max")
        }
        "clamp" => {
            // `clamp(MIN, VAL, MAX)` is `max(MIN, min(VAL, MAX))`; `none`
            // removes a bound.
            let parts: Vec<&[Tok]> = args.split(|t| *t == Tok::Comma).collect();
            let [low, value, high] = parts[..] else {
                return None;
            };
            let bound = |tokens: &[Tok]| -> Option<Option<Value>> {
                match super::syntax::trim(tokens) {
                    [Tok::Ident(word)] if word.eq_ignore_ascii_case("none") => Some(None),
                    _ => sum(tokens, units, depth + 1).map(Some),
                }
            };
            let (low, high) = (bound(low)?, bound(high)?);
            let mut value = sum(value, units, depth + 1)?;
            if let Some(high) = high {
                value = extreme(vec![value, high], false)?;
            }
            if let Some(low) = low {
                value = extreme(vec![low, value], true)?;
            }
            Some(value)
        }
        _ => None,
    }
}

fn arguments(args: &[Tok], units: Units, depth: u32) -> Option<Vec<Value>> {
    args.split(|t| *t == Tok::Comma)
        .map(|part| sum(part, units, depth + 1))
        .collect()
}

/// The smallest or largest of `values`. Arguments whose order is known
/// before layout are compared now; the others (`min(100%, 120mm)`) make the
/// result symbolic.
fn extreme(values: Vec<Value>, largest: bool) -> Option<Value> {
    let mut values = values.into_iter();
    let mut out = values.next()?;
    let pick = |a: f32, b: f32| if largest { a.max(b) } else { a.min(b) };
    // Arguments that could not be compared with `out`. Dropping an argument
    // only when a kept one beats it leaves the result unchanged.
    let mut undecided = Vec::new();
    for value in values {
        if (out.kind == Kind::Number) != (value.kind == Kind::Number) {
            return None;
        }
        if out.symbolic.is_some() || value.symbolic.is_some() {
            undecided.push(value);
        } else if out.pct == value.pct {
            // Same percentage part (none at all for numbers and lengths):
            // the absolute parts decide.
            if pick(out.abs, value.abs) != out.abs {
                out = value;
            }
        } else if out.abs == value.abs {
            // Percentages resolve against sizes, which are never negative,
            // so the larger fraction is the larger value.
            if pick(out.pct, value.pct) != out.pct {
                out = value;
            }
        } else {
            // `min(100%, 500pt)`: which one is smaller depends on the
            // containing block.
            undecided.push(value);
        }
    }
    if undecided.is_empty() {
        return Some(out);
    }
    let count = u16::try_from(undecided.len() + 1).ok()?;
    let mut ops = out.into_ops();
    for value in undecided {
        ops.extend(value.into_ops());
    }
    ops.push(if largest {
        Op::Max(count)
    } else {
        Op::Min(count)
    });
    Some(Value::symbolic(ops))
}

/// `<product> [ [ '+' | '-' ] <product> ]*`. The `+` and `-` operators must
/// be surrounded by whitespace, which is what tells `1px - 2px` from the
/// two values `1px -2px`.
fn sum(tokens: &[Tok], units: Units, depth: u32) -> Option<Value> {
    let tokens = super::syntax::trim(tokens);
    let mut pos = 0;
    let mut total = product(tokens, &mut pos, units, depth)?;
    while pos < tokens.len() {
        let operator = skip_whitespace(tokens, pos);
        let sign = match tokens.get(operator)? {
            Tok::Delim('+') => 1.0,
            Tok::Delim('-') => -1.0,
            _ => return None,
        };
        let right = skip_whitespace(tokens, operator + 1);
        if operator == pos || right == operator + 1 {
            return None;
        }
        pos = right;
        let right = product(tokens, &mut pos, units, depth)?;
        total = total.add(right, sign)?;
    }
    Some(total)
}

/// The position of the first token at or after `pos` that is not
/// whitespace. `var()` substitution can leave several whitespace tokens in
/// a row, which the tokenizer alone never produces.
fn skip_whitespace(tokens: &[Tok], mut pos: usize) -> usize {
    while tokens.get(pos) == Some(&Tok::Whitespace) {
        pos += 1;
    }
    pos
}

/// `<value> [ [ '*' | '/' ] <value> ]*`, with optional whitespace around
/// the operators.
fn product(tokens: &[Tok], pos: &mut usize, units: Units, depth: u32) -> Option<Value> {
    let mut total = operand(tokens.get(*pos)?, units, depth)?;
    *pos += 1;
    loop {
        let operator = skip_whitespace(tokens, *pos);
        let divide = match tokens.get(operator) {
            Some(Tok::Delim('*')) => false,
            Some(Tok::Delim('/')) => true,
            _ => return Some(total),
        };
        let next = skip_whitespace(tokens, operator + 1);
        let right = operand(tokens.get(next)?, units, depth)?;
        *pos = next + 1;
        total = if divide {
            total.divide(right)?
        } else {
            total.multiply(right)?
        };
    }
}

fn operand(tok: &Tok, units: Units, depth: u32) -> Option<Value> {
    match tok {
        Tok::Number(v) => Some(Value::number(*v)),
        Tok::Percentage(p) => Some(Value::percentage(p / 100.0)),
        Tok::Dimension(v, unit) => values::dimension(*v, unit, units).map(Value::length),
        Tok::Block('(', inner) if depth < MAX_DEPTH => sum(inner, units, depth + 1),
        Tok::Function(name, args) => function(name, args, units, depth + 1),
        Tok::Ident(word) => match word.to_ascii_lowercase().as_str() {
            "pi" => Some(Value::number(std::f32::consts::PI)),
            "e" => Some(Value::number(std::f32::consts::E)),
            _ => None,
        },
        _ => None,
    }
}

/// One step of a symbolic expression, in postfix order.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    /// Pushes `abs + pct × base`.
    Linear { abs: f32, pct: f32 },
    /// Pops two values and pushes their sum.
    Add,
    /// Multiplies the value on top.
    Scale(f32),
    /// Pops that many values and pushes the smallest.
    Min(u16),
    /// Pops that many values and pushes the largest.
    Max(u16),
}

impl Op {
    /// Appends a bit-exact key, so that equal expressions share one entry.
    fn key(self, out: &mut Vec<u32>) {
        match self {
            Op::Linear { abs, pct } => out.extend([0, abs.to_bits(), pct.to_bits()]),
            Op::Add => out.push(1),
            Op::Scale(factor) => out.extend([2, factor.to_bits()]),
            Op::Min(n) => out.extend([3, u32::from(n)]),
            Op::Max(n) => out.extend([4, u32::from(n)]),
        }
    }
}

/// A symbolic length-percentage ([`Len::Expr`]). It is valid during the
/// render that computed it only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExprId {
    index: u32,
    generation: u32,
}

#[derive(Default)]
struct Table {
    generation: u32,
    exprs: Vec<Box<[Op]>>,
    index: HashMap<Vec<u32>, u32>,
}

thread_local! {
    static TABLE: RefCell<Table> = RefCell::new(Table::default());
}

/// Forgets the symbolic expressions of the previous render on this thread.
/// Called when a render starts.
pub fn reset() {
    TABLE.with(|table| {
        let mut table = table.borrow_mut();
        table.generation = table.generation.wrapping_add(1);
        table.exprs.clear();
        table.index.clear();
    });
}

fn intern(ops: Vec<Op>) -> ExprId {
    let mut key = Vec::with_capacity(ops.len() * 3);
    for op in &ops {
        op.key(&mut key);
    }
    TABLE.with(|table| {
        let mut table = table.borrow_mut();
        let generation = table.generation;
        if let Some(&index) = table.index.get(&key) {
            return ExprId { index, generation };
        }
        let index = u32::try_from(table.exprs.len()).expect("fewer than 2^32 expressions");
        table.exprs.push(ops.into_boxed_slice());
        table.index.insert(key, index);
        ExprId { index, generation }
    })
}

/// Resolves a symbolic expression with percentages of `base`.
///
/// # Panics
///
/// When `id` comes from an earlier render: computed styles never outlive
/// the render that computed them, so this is a bug, not bad input.
pub fn resolve(id: ExprId, base: f32) -> f32 {
    TABLE.with(|table| {
        let table = table.borrow();
        assert_eq!(
            id.generation, table.generation,
            "a math expression was resolved after its render ended"
        );
        run(&table.exprs[id.index as usize], base)
    })
}

fn run(ops: &[Op], base: f32) -> f32 {
    let mut stack: Vec<f32> = Vec::with_capacity(ops.len());
    for &op in ops {
        match op {
            Op::Linear { abs, pct } => stack.push(abs + pct * base),
            Op::Add => {
                let right = stack.pop().unwrap_or(0.0);
                let left = stack.pop().unwrap_or(0.0);
                stack.push(left + right);
            }
            Op::Scale(factor) => {
                if let Some(top) = stack.last_mut() {
                    *top *= factor;
                }
            }
            Op::Min(count) | Op::Max(count) => {
                let start = stack.len().saturating_sub(usize::from(count));
                let largest = matches!(op, Op::Max(_));
                let value = stack
                    .drain(start..)
                    .reduce(|a, b| if largest { a.max(b) } else { a.min(b) })
                    .unwrap_or(0.0);
                stack.push(value);
            }
        }
    }
    stack.pop().unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::syntax::parse;

    const UNITS: Units = Units {
        em: 10.0,
        rem: 12.0,
    };

    fn compute(css: &str) -> Option<Math> {
        let tokens = parse(css);
        assert_eq!(tokens.len(), 1, "`{css}` should be one function");
        evaluate(&tokens[0], UNITS)
    }

    fn length(css: &str) -> Option<Len> {
        match compute(css)? {
            Math::Length(len) => Some(len),
            Math::Number(_) => None,
        }
    }

    fn number(css: &str) -> Option<f32> {
        match compute(css)? {
            Math::Number(v) => Some(v),
            Math::Length(_) => None,
        }
    }

    #[test]
    fn arithmetic_and_precedence() {
        assert_eq!(number("calc(1 + 2 * 3)"), Some(7.0));
        assert_eq!(number("calc((1 + 2) * 3)"), Some(9.0));
        assert_eq!(number("calc(10 / 4)"), Some(2.5));
        assert_eq!(number("calc(2*3)"), Some(6.0));
        assert_eq!(number("calc( 8 / 2 / 2 )"), Some(2.0));
        assert_eq!(number("calc(1 - 2 - 3)"), Some(-4.0));
        assert!((number("calc(2 * pi)").unwrap() - std::f32::consts::TAU).abs() < 1e-6);
    }

    #[test]
    fn lengths_fold_to_points() {
        assert_eq!(length("calc(1in + 4px)"), Some(Len::Abs(75.0)));
        assert_eq!(length("calc(2em - 1rem)"), Some(Len::Abs(8.0)));
        assert_eq!(length("calc(3 * 2pt)"), Some(Len::Abs(6.0)));
        assert_eq!(length("calc(2pt * 3)"), Some(Len::Abs(6.0)));
        assert_eq!(length("calc(10pt / 4)"), Some(Len::Abs(2.5)));
        assert_eq!(length("calc(-1 * (4pt + 6pt))"), Some(Len::Abs(-10.0)));
        assert_eq!(length("calc(calc(1pt + 2pt) * 2)"), Some(Len::Abs(6.0)));
    }

    #[test]
    fn percentages_stay_symbolic() {
        assert_eq!(length("calc(25% + 25%)"), Some(Len::Pct(0.5)));
        assert_eq!(
            length("calc(100% - 40pt)"),
            Some(Len::Calc {
                abs: -40.0,
                pct: 1.0
            })
        );
        assert_eq!(
            length("calc((100% - 40pt) / 2)"),
            Some(Len::Calc {
                abs: -20.0,
                pct: 0.5
            })
        );
        // The type is that of the expression, whatever the values.
        assert_eq!(
            length("calc(0% + 5pt)"),
            Some(Len::Calc { abs: 5.0, pct: 0.0 })
        );
    }

    #[test]
    fn type_errors_are_invalid() {
        for css in [
            "calc(1pt * 2pt)",
            "calc(4 / 2pt)",
            "calc(4pt / 2pt)",
            "calc(1pt / 0)",
            "calc(1 + 2pt)",
            "calc(50% + 1)",
            "calc()",
            "calc(1pt +)",
            "calc(* 2)",
            "calc(1pt 2pt)",
            "calc(1pt, 2pt)",
            "calc(1zz + 1pt)",
            "calc(1pt + auto)",
            "calc(1e30 * 1e30)",
        ] {
            assert_eq!(compute(css), None, "`{css}` should be invalid");
        }
    }

    #[test]
    fn additive_operators_need_whitespace() {
        assert_eq!(length("calc(5pt - 2pt)"), Some(Len::Abs(3.0)));
        assert_eq!(length("calc(5pt - -2pt)"), Some(Len::Abs(7.0)));
        // `-2pt` and `+2pt` are signed numbers here, not operations.
        assert_eq!(compute("calc(5pt -2pt)"), None);
        assert_eq!(compute("calc(5pt +2pt)"), None);
        assert_eq!(compute("calc(5pt - (2pt)+ 1pt)"), None);
        assert_eq!(compute("calc(5pt -(2pt))"), None);
    }

    #[test]
    fn min_max_clamp() {
        assert_eq!(length("min(10pt, 2em, 1in)"), Some(Len::Abs(10.0)));
        assert_eq!(length("max(10pt, 2em, 1in)"), Some(Len::Abs(72.0)));
        assert_eq!(length("max(10%, 30%)"), Some(Len::Pct(0.3)));
        assert_eq!(number("min(3, 2 * 4)"), Some(3.0));
        assert_eq!(length("clamp(10pt, 5pt, 20pt)"), Some(Len::Abs(10.0)));
        assert_eq!(length("clamp(10pt, 50pt, 20pt)"), Some(Len::Abs(20.0)));
        assert_eq!(length("clamp(10pt, 15pt, 20pt)"), Some(Len::Abs(15.0)));
        assert_eq!(length("clamp(none, 15pt, 10pt)"), Some(Len::Abs(10.0)));
        assert_eq!(length("clamp(10pt, 5pt, none)"), Some(Len::Abs(10.0)));
        // The minimum wins over the maximum when they cross.
        assert_eq!(length("clamp(30pt, 15pt, 20pt)"), Some(Len::Abs(30.0)));
        assert_eq!(
            length("calc(min(4pt, 6pt) + max(1pt, 2pt))"),
            Some(Len::Abs(6.0))
        );
        // Same percentage on both sides: the lengths decide.
        assert_eq!(
            length("max(50% + 4pt, 50% + 9pt)"),
            Some(Len::Calc { abs: 9.0, pct: 0.5 })
        );
        assert_eq!(length("min(100% - 4pt)"), length("calc(100% - 4pt)"));
    }

    #[test]
    fn mismatched_arguments_are_invalid() {
        assert_eq!(compute("max(1, 2pt)"), None);
        assert_eq!(compute("min(1, 50%)"), None);
        assert_eq!(compute("min()"), None);
        assert_eq!(compute("clamp(1pt, 2pt)"), None);
        assert_eq!(compute("calc(min(100%, 1pt) + 1)"), None);
        assert_eq!(compute("calc(min(100%, 1pt) * 2pt)"), None);
    }

    /// Resolves a symbolic length-percentage at each base.
    fn at(css: &str, bases: &[f32]) -> Vec<f32> {
        let Some(Len::Expr(id)) = length(css) else {
            panic!("`{css}` should stay symbolic, got {:?}", length(css));
        };
        bases.iter().map(|&base| resolve(id, base)).collect()
    }

    #[test]
    fn percentage_and_length_comparisons_wait_for_layout() {
        reset();
        assert_eq!(at("min(100%, 500pt)", &[200.0, 800.0]), [200.0, 500.0]);
        assert_eq!(at("max(50%, 2em)", &[10.0, 100.0]), [20.0, 50.0]);
        // `clamp(MIN, VAL, MAX)`; the minimum wins when the bounds cross.
        assert_eq!(
            at("clamp(10pt, 40%, 30pt)", &[0.0, 50.0, 1000.0]),
            [10.0, 20.0, 30.0]
        );
        assert_eq!(at("clamp(50%, 10pt, 20pt)", &[0.0, 100.0]), [10.0, 50.0]);
        assert_eq!(at("clamp(none, 50%, 20pt)", &[10.0, 100.0]), [5.0, 20.0]);
        // Arithmetic on a comparison, including a negative factor that turns
        // a minimum into a maximum.
        assert_eq!(
            at("calc(min(100%, 100pt) + 10pt)", &[50.0, 500.0]),
            [60.0, 110.0]
        );
        assert_eq!(
            at("calc(-2 * min(100%, 100pt) / 4)", &[50.0, 500.0]),
            [-25.0, -50.0]
        );
        assert_eq!(
            at("calc(100% - max(50%, 40pt))", &[60.0, 200.0]),
            [20.0, 100.0]
        );
        assert_eq!(
            at(
                "min(100% - 20pt, 300pt, 50% + 10pt)",
                &[40.0, 400.0, 1000.0]
            ),
            [20.0, 210.0, 300.0]
        );
        // Decidable arguments are still folded away.
        assert_eq!(
            at("min(100%, 50pt, 80pt, 120%)", &[10.0, 90.0]),
            [10.0, 50.0]
        );
    }

    #[test]
    fn equal_expressions_share_one_entry_per_render() {
        reset();
        let a = length("min(100%, 10pt)");
        assert_eq!(a, length("min( 100% , 10pt )"));
        assert_ne!(a, length("min(100%, 11pt)"));
        reset();
        assert_ne!(a, length("min(100%, 10pt)"), "a new render, a new handle");
    }

    #[test]
    #[should_panic(expected = "after its render ended")]
    fn a_handle_from_an_earlier_render_is_a_bug() {
        reset();
        let Some(Len::Expr(id)) = length("min(100%, 10pt)") else {
            panic!("symbolic");
        };
        reset();
        resolve(id, 1.0);
    }

    #[test]
    fn folding_rewrites_math_functions_only() {
        let plain = parse("1pt solid red");
        assert!(matches!(fold(&plain, UNITS, false), Some(Cow::Borrowed(_))));

        let value = parse("calc(1pt + 2pt) calc(2 * 3) calc(10% * 2) calc(50% - 1pt)");
        let folded = fold(&value, UNITS, false).unwrap();
        assert_eq!(folded[0], Tok::Dimension(3.0, "pt".into()));
        assert_eq!(folded[2], Tok::Number(6.0));
        assert_eq!(folded[4], Tok::Percentage(20.0));
        // A length-percentage sum has no plain token.
        assert_eq!(folded[6], value[6]);

        let nested = parse("translate(calc(1pt * 2), 4pt)");
        let folded = fold(&nested, UNITS, false).unwrap();
        let Tok::Function(_, args) = &folded[0] else {
            panic!("the outer function is kept");
        };
        assert_eq!(args[0], Tok::Dimension(2.0, "pt".into()));

        assert_eq!(fold(&parse("calc(1pt * 1pt)"), UNITS, false), None);
    }

    #[test]
    fn folding_clamps_to_the_allowed_range() {
        let value = parse("calc(1pt - 5pt) calc(1 - 3) calc(-20%)");
        let folded = fold(&value, UNITS, true).unwrap();
        assert_eq!(folded[0], Tok::Dimension(0.0, "pt".into()));
        assert_eq!(folded[2], Tok::Number(0.0));
        assert_eq!(folded[4], Tok::Percentage(0.0));
        let folded = fold(&value, UNITS, false).unwrap();
        assert_eq!(folded[0], Tok::Dimension(-4.0, "pt".into()));

        // A comparison only layout decides is clamped there.
        reset();
        let value = parse("min(100% - 50pt, 10pt)");
        let folded = fold(&value, UNITS, true).unwrap();
        let Some(Len::Expr(id)) = values::length_pct(&folded[0], UNITS) else {
            panic!("symbolic: {folded:?}");
        };
        assert_eq!(resolve(id, 20.0), 0.0);
        assert_eq!(resolve(id, 55.0), 5.0);
        assert_eq!(fold(&value, UNITS, false).unwrap()[0], value[0]);
    }

    #[test]
    fn deep_nesting_is_rejected_not_overflowed() {
        let mut css = String::from("1pt");
        for _ in 0..200 {
            css = format!("calc({css})");
        }
        assert_eq!(compute(&css), None);
        let mut css = String::from("1pt");
        for _ in 0..8 {
            css = format!("calc(({css}) * 1)");
        }
        assert_eq!(length(&css), Some(Len::Abs(1.0)));
    }
}
