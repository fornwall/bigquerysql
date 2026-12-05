use std::fmt;
use std::hash::{Hash, Hasher};

use super::Expr;
use crate::spine::{Holes, Spine, SpineHash, SpineNode};

impl Drop for Expr {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        self.detach_children(&mut stack);
        while let Some(mut node) = stack.pop() {
            node.detach_children(&mut stack);
        }
    }
}

macro_rules! spine_head_variant_pattern {
    ($variant:ident,) => { Expr::$variant { .. } };
    ($variant:ident, $field:ident : spine_opt, $($rest:tt)*) => {
        Expr::$variant { $field: Some(_), .. }
    };
    ($variant:ident, $field:ident : $slot:ident, $($rest:tt)*) => {
        spine_head_variant_pattern!($variant, $($rest)*)
    };
}

pub(crate) use spine_head_variant_pattern;

macro_rules! spine_variants {
    (
        chaining {
            $( $variant:ident { $( $field:ident : $slot:ident ),* $(,)? } ),* $(,)?
        }
        terminal {
            $( $leaf:ident : $leaf_shape:ident $( {
                $( $leaf_field:ident ),* $(,)?
            } )? ),* $(,)?
        }
    ) => {
        impl SpineNode for Expr {
            #[expect(unused_variables)]
            fn spine_child(&self) -> Option<&Expr> {
                match self {
                    $(
                        Expr::$variant { $($field),* } => {
                            Option::<&Expr>::None
                                $( .or($crate::spine::spine_slot!(link $field, $slot)) )*
                        }
                    )*
                    $(
                        spine_variants!(@terminal_pattern
                            $leaf, $leaf_shape $( { $($leaf_field),* } )?
                        ) => None,
                    )*
                }
            }

            #[expect(unused_variables)]
            fn clone_with_spine_child(&self, child: Expr) -> Expr {
                match self {
                    $(
                        Expr::$variant { $($field),* } => Expr::$variant {
                            $( $field: $crate::spine::spine_slot!(
                                rebuild $field, child, $slot, Spine
                            ), )*
                        },
                    )*
                    _ => unreachable!("only the ten spine variants have a spine child"),
                }
            }

            #[expect(unused_variables)]
            fn eq_without_spine_child(&self, other: &Expr) -> bool {
                match self {
                    $(
                        Expr::$variant { $($field),* } => {
                            let shell = ( $( $crate::spine::spine_slot!(shell $field, $slot), )* );
                            match other {
                                Expr::$variant { $($field),* } => {
                                    shell
                                        == ($( $crate::spine::spine_slot!(shell $field, $slot), )*)
                                }
                                _ => false,
                            }
                        }
                    )*
                    _ => false,
                }
            }

            #[expect(unused_variables)]
            fn fmt_spine_shell<'a>(
                &'a self,
                f: &mut fmt::Formatter<'_>,
                h: &Holes<'a>,
            ) -> fmt::Result {
                match self {
                    $(
                        Expr::$variant { $($field),* } => f
                            .debug_struct(stringify!($variant))
                            $( .field(
                                stringify!($field),
                                $crate::spine::spine_slot!(debug $field, h, $slot),
                            ) )*
                            .finish(),
                    )*
                    _ => unreachable!("only the ten spine variants have a spine child"),
                }
            }
        }

        impl SpineHash for Expr {
            #[expect(unused_variables)]
            fn hash_without_spine_child<H: Hasher>(&self, state: &mut H) {
                std::mem::discriminant(self).hash(state);
                match self {
                    $(
                        Expr::$variant { $($field),* } => {
                            $( $crate::spine::spine_slot!(hash $field, state, $slot); )*
                        }
                    )*
                    _ => unreachable!("only the ten spine variants have a spine child"),
                }
            }
        }

        macro_rules! spine_head_pattern {
            () => {
                $( spine_head_variant_pattern!($variant, $($field : $slot,)*) )|*
            };
        }

        pub(crate) use spine_head_pattern;
    };

    (@terminal_pattern $leaf:ident, tuple) => { Expr::$leaf(_) };
    (@terminal_pattern $leaf:ident, record { $( $field:ident ),* }) => {
        Expr::$leaf { $( $field: _, )* }
    };
}

spine_variants! {
    chaining {
        Unary { op: copy, operand: spine, span: copy },
        Binary { op: copy, left: spine, right: clone, span: copy },
        BitwiseShift { op: copy, left: spine, right: clone, shift_loc: copy, span: copy },
        GraphIsLabeled { expr: spine, is_not: copy, label: clone, span: copy },
        ArrayElement { array: spine, position: clone, bracket_loc: copy, span: copy },
        CastOperator { operand: spine, type_name: clone, is_safe: copy, span: copy },
        DotIdentifier { expr: spine, name: clone, span: copy },
        DotGeneralizedField { expr: spine, path: clone, span: copy },
        BracedConstructorExtendedExpr { expr: spine, ctor: clone, span: copy },
        FunctionCall {
            name: clone,
            chained_base: spine_opt,
            args: clone,
            distinct: copy,
            modifiers: clone,
            hint: clone,
            span: copy,
        },
    }
    terminal {
        IntLiteral: record { text, span },
        FloatLiteral: record { text, span },
        StringLiteral: record { components, value, span },
        BytesLiteral: record { components, value, span },
        BoolLiteral: record { value, span },
        NullLiteral: record { span },
        DefaultLiteral: record { span },
        TypedLiteral: record { kind, value, span },
        RangeLiteral: record { ty, value, span },
        Path: tuple,
        Parenthesized: record { inner, span },
        AnalyticFunctionCall: record {
            function,
            window,
            span,
        },
        SequenceArg: record { path, span },
        ModelArg: record { path, span },
        FunctionRefArg: record { path, span },
        InputTableArgument: record { span },
        Lambda: record { params, body, span },
        ExpressionWithAlias: record { expr, alias, span },
        Star: record { span },
        NamedArgument: record { name, value, span },
        Concat: record { operands, span },
        And: record { conjuncts, span },
        Or: record { disjuncts, span },
        Between: record {
            operand,
            low,
            high,
            negated,
            between_loc,
            span,
        },
        In: record {
            operand,
            hint,
            rhs,
            negated,
            in_loc,
            span,
        },
        Quantified: record {
            left,
            op,
            op_loc,
            quantifier,
            quantifier_span,
            hint,
            rhs,
            span,
        },
        ExpressionSubquery: record {
            modifier,
            hint,
            query,
            span,
        },
        Case: record {
            operand,
            when_thens,
            else_result,
            span,
        },
        Cast: record {
            operand,
            type_name,
            format,
            is_safe,
            span,
        },
        WithExpression: record {
            select_list,
            select_list_span,
            expr,
            span,
        },
        Extract: record {
            part,
            source,
            time_zone,
            span,
        },
        IntervalExpr: record {
            value,
            part,
            part_to,
            span,
        },
        ReplaceFields: record { expr, args, span },
        ArrayConstructor: record { ty, elements, span },
        StructConstructorWithParens: record { fields, span },
        StructConstructorWithKeyword: record { ty, args, span },
        BracedConstructor: tuple,
        BracedNewConstructor: record { ty, ctor, span },
        StructBracedConstructor: record { ty, ctor, span },
        TypedBracedConstructor: record { ty, ctor, span },
        UpdateConstructor: record {
            function,
            ctor,
            span,
        },
        NewConstructor: record { ty, args, span },
        NamedParameter: record { name, span },
        PositionalParameter: record { position, span },
        Unpack: record { operand, span },
        ColumnListSpec: record { expr, span },
        SystemVariable: record { path, span },
    }
}
