//! Bounds the loops of an effect pack's shader. naga validation bounds a pack's WGSL in
//! everything but its loops, so a loop that never ends (or runs for minutes) would hang
//! the GPU until the OS resets it, taking every GPU user on the machine with it. Before a
//! pack's shader is built, its module is rewritten so that each invocation counts the
//! iterations of all its loops together, in a private variable, and every loop breaks
//! once that count passes [`LOOP_LIMIT`]. A shader that loops forever then ends, on any
//! GPU, whether or not it has the timestamp queries the GPU-time guard needs; one that
//! is merely heavy is left to that guard. The built-in shaders are not rewritten.
//!
//! A loop's first statements become, in WGSL terms:
//!
//! ```wgsl
//! jstream_loop_count = jstream_loop_count + 1u;
//! if jstream_loop_count > LOOP_LIMIT { break; }
//! ```
//!
//! The count is per invocation, so the break it adds is non-uniform control flow. naga's
//! uniformity analysis doesn't hold a `break` against what follows it, so a pack's
//! `textureSample` in a loop is still accepted (`every_loop_is_bounded_and_the_module_stays_valid`
//! holds this).
//!
//! wgpu takes the rewritten module as it is (`ShaderSource::Naga`) and validates it as it
//! does WGSL.

use naga::{
    AddressSpace, Arena, BinaryOperator, Block, Expression, Function, GlobalVariable, Handle,
    Literal, Module, Range, Scalar, Span, Statement, Type, TypeInner,
};

/// The most loop iterations one invocation of a pack's shader runs, all its loops
/// together. Far more than a pass does in a frame's budget (a 64 × 64 blur is 4,096
/// taps, a 128-step ray march with 8 octaves of noise at each step about 1,000), and
/// few enough that a loop meant to run forever ends. It bounds termination, not frame
/// time: a heavy loop body run this many times per pixel can still take seconds.
pub(crate) const LOOP_LIMIT: u32 = 65_536;

/// The name of the count each invocation keeps, for a backend's output. Names don't bind
/// in naga's module, so a pack's own variable of the same name is another variable.
const COUNT: &str = "jstream_loop_count";

/// `source`, parsed, with every loop bounded by [`LOOP_LIMIT`] as the module docs say.
/// A source naga can't parse is an error, with naga's message.
pub(crate) fn bounded(source: &str) -> Result<Module, String> {
    let mut module =
        naga::front::wgsl::parse_str(source).map_err(|error| error.emit_to_string(source))?;
    let span = Span::UNDEFINED;
    let ty = module.types.insert(
        Type {
            name: None,
            inner: TypeInner::Scalar(Scalar::U32),
        },
        span,
    );
    let zero = module
        .global_expressions
        .append(Expression::Literal(Literal::U32(0)), span);
    let count = module.global_variables.append(
        GlobalVariable {
            name: Some(COUNT.to_owned()),
            space: AddressSpace::Private,
            binding: None,
            ty,
            init: Some(zero),
            memory_decorations: naga::MemoryDecorations::empty(),
        },
        span,
    );
    let functions = module
        .functions
        .iter_mut()
        .map(|(_, function)| function)
        .chain(
            module
                .entry_points
                .iter_mut()
                .map(|entry| &mut entry.function),
        );
    for function in functions {
        bound_function(function, count);
    }
    Ok(module)
}

/// Bounds every loop in `function`.
fn bound_function(function: &mut Function, count: Handle<GlobalVariable>) {
    let Function {
        expressions, body, ..
    } = function;
    bound_block(body, expressions, count);
}

/// Bounds every loop in `block` and the blocks within it.
fn bound_block(
    block: &mut Block,
    expressions: &mut Arena<Expression>,
    count: Handle<GlobalVariable>,
) {
    for (statement, _) in block.span_iter_mut() {
        match statement {
            Statement::Block(inner) => bound_block(inner, expressions, count),
            Statement::If { accept, reject, .. } => {
                bound_block(accept, expressions, count);
                bound_block(reject, expressions, count);
            }
            Statement::Switch { cases, .. } => {
                for case in cases {
                    bound_block(&mut case.body, expressions, count);
                }
            }
            Statement::Loop {
                body, continuing, ..
            } => {
                bound_block(body, expressions, count);
                bound_block(continuing, expressions, count);
                let mut guarded = guard(expressions, count);
                guarded.extend_block(std::mem::take(body));
                *body = guarded;
            }
            _ => {}
        }
    }
}

/// The statements a loop's body starts with: add one to the count, and break past the
/// limit. Each loop has expressions of its own, as naga emits an expression once.
fn guard(expressions: &mut Arena<Expression>, count: Handle<GlobalVariable>) -> Block {
    let span = Span::UNDEFINED;
    // Literals and globals are never emitted; the rest are, in one range.
    let pointer = expressions.append(Expression::GlobalVariable(count), span);
    let one = expressions.append(Expression::Literal(Literal::U32(1)), span);
    let limit = expressions.append(Expression::Literal(Literal::U32(LOOP_LIMIT)), span);
    let before = expressions.append(Expression::Load { pointer }, span);
    let after = expressions.append(
        Expression::Binary {
            op: BinaryOperator::Add,
            left: before,
            right: one,
        },
        span,
    );
    let over = expressions.append(
        Expression::Binary {
            op: BinaryOperator::Greater,
            left: after,
            right: limit,
        },
        span,
    );
    let mut block = Block::with_capacity(3);
    block.push(Statement::Emit(Range::new_from_bounds(before, over)), span);
    block.push(
        Statement::Store {
            pointer,
            value: after,
        },
        span,
    );
    block.push(
        Statement::If {
            condition: over,
            accept: Block::from_vec(vec![Statement::Break]),
            reject: Block::new(),
        },
        span,
    );
    block
}

#[cfg(test)]
mod tests {
    use super::{LOOP_LIMIT, bounded};
    use naga::valid::{Capabilities, ValidationFlags, Validator};
    use naga::{Block, Statement};

    /// A fragment shader sampling a texture in a loop of a helper, and looping in a
    /// nested loop, a `while` and a `switch`.
    const LOOPS: &str = "
        @group(0) @binding(0) var t: texture_2d<f32>;
        @group(0) @binding(1) var s: sampler;

        fn blur(uv: vec2<f32>) -> vec4<f32> {
            var c = vec4<f32>(0.0);
            for (var i = 0; i < 8; i++) {
                c += textureSample(t, s, uv + vec2<f32>(f32(i) * 0.01, 0.0));
            }
            return c / 8.0;
        }

        @fragment fn fs(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
            var c = blur(uv);
            var n = 0u;
            loop {
                loop {
                    n += 1u;
                    if n > 3u { break; }
                }
                switch n {
                    case 4u: { while c.x < 1.0 { c.x += 0.5; } }
                    default: {}
                }
                if n > 2u { break; }
            }
            return c;
        }
    ";

    /// The loops in `block` and the blocks within it, outermost first.
    fn loops(block: &Block, found: &mut Vec<Block>) {
        for statement in block.iter() {
            match statement {
                Statement::Block(inner) => loops(inner, found),
                Statement::If { accept, reject, .. } => {
                    loops(accept, found);
                    loops(reject, found);
                }
                Statement::Switch { cases, .. } => {
                    for case in cases {
                        loops(&case.body, found);
                    }
                }
                Statement::Loop {
                    body, continuing, ..
                } => {
                    found.push(body.clone());
                    loops(body, found);
                    loops(continuing, found);
                }
                _ => {}
            }
        }
    }

    fn validate(module: &naga::Module) -> Result<(), String> {
        Validator::new(ValidationFlags::all(), Capabilities::default())
            .validate(module)
            .map(drop)
            .map_err(|error| format!("{error:?}"))
    }

    /// Every loop, in a helper and an entry point, nested or in a `switch`, starts by
    /// counting and breaking past the limit, and the module is still valid: the break
    /// the count adds doesn't make naga refuse the `textureSample` in a loop for
    /// non-uniform control flow.
    #[test]
    fn every_loop_is_bounded_and_the_module_stays_valid() {
        let plain = naga::front::wgsl::parse_str(LOOPS).expect("parses");
        validate(&plain).expect("the source is valid");
        let module = bounded(LOOPS).expect("bounded");
        validate(&module).expect("the bounded module is valid");
        let mut found = Vec::new();
        for (_, function) in module.functions.iter() {
            loops(&function.body, &mut found);
        }
        for entry in &module.entry_points {
            loops(&entry.function.body, &mut found);
        }
        // The `for` in `blur`, the two `loop`s and the `while`.
        assert_eq!(found.len(), 4);
        for body in &found {
            let first: Vec<_> = body.iter().take(3).collect();
            assert!(
                matches!(
                    first.as_slice(),
                    [
                        Statement::Emit(_),
                        Statement::Store { .. },
                        Statement::If { .. }
                    ]
                ),
                "{first:?}"
            );
        }
        let limit = naga::Expression::Literal(naga::Literal::U32(LOOP_LIMIT));
        let limits = module
            .entry_points
            .iter()
            .map(|entry| &entry.function)
            .chain(module.functions.iter().map(|(_, function)| function))
            .flat_map(|function| function.expressions.iter())
            .filter(|(_, expression)| **expression == limit)
            .count();
        assert_eq!(limits, 4, "one limit for each loop");
    }

    /// A source naga can't parse is an error with naga's message, not a panic.
    #[test]
    fn a_source_naga_cant_parse_is_an_error() {
        let error = bounded("@fragment fn fs( -> {").expect_err("refused");
        assert!(error.contains("error"), "{error}");
    }
}
