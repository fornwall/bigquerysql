//! The `node!` macro, which defines a syntax node type together with its rendering in
//! [`Visitable::debug_string`](super::visit::Visitable::debug_string) and its children for
//! [`super::visit`].
//!
//! A struct node lists its fields after a prefix saying how the tree holds them:
//! `!field: Type` is a child node, `?field: Type` an optional one and `..field: Type` a list
//! of them; `!field: Box<Type>` and `?field: Box<Type>` box the child, `!field: {Type}`
//! holds a value whose children count as this node's own, and `-field: Type` is data
//! outside the tree. The macro adds a `span` field. The rendering labels a node with its
//! type name, `as "label"`, a `label: |node| expression`, or, for `create`, the type name
//! and the statement's `CREATE` modifiers. One invocation can define several struct nodes.
//! `enum Name { Variant(Type), ... }` defines a node that is one of several node types.

macro_rules! node {
    ($(#[$attr:meta])* enum $ty:ident { $($body:tt)* }) => {
        $crate::ast::node::node!(@variants $ty [$(#[$attr])*] [] $($body)* ,);
    };

    ($(#[$attr:meta])* create $(($scope:ident))? $ty:ident { $($body:tt)* }) => {
        $crate::ast::node::node!(
            @emit $ty [$(#[$attr])*] [create $($scope)?] [] [] [] $($body)* ,
        );
    };

    ($(#[$attr:meta])* $ty:ident label: |$n:ident| $label:expr, { $($body:tt)* }) => {
        $crate::ast::node::node!(
            @emit $ty [$(#[$attr])*] [label $n $label] [] [] [] $($body)* ,
        );
    };

    (
        $(
            $(#[$attr:meta])*
            $ty:ident $(as $label:literal)? { $($body:tt)* }
        ),+ $(,)?
    ) => {$(
        $crate::ast::node::node!(@emit $ty [$(#[$attr])*] [$(as $label)?] [] [] [] $($body)* ,);
    )+};

    (@emit $ty:ident [$($a:tt)*] [$($l:tt)*] [$($decl:tt)*] [$($slot:tt)*] [$($kid:tt)*]) => {
        $crate::ast::node::node!(@struct $ty [$($a)*] [$($decl)*]);
        $crate::ast::node::node!(@dump $ty [$($l)*] [$($slot)*]);
        $crate::ast::node::node!(@visit $ty [$($kid)*]);
    };
    (@emit $ty:ident $a:tt $l:tt $d:tt $s:tt $k:tt , $($rest:tt)*) => {
        $crate::ast::node::node!(@emit $ty $a $l $d $s $k $($rest)*);
    };
    (@emit $ty:ident $a:tt $l:tt [$($d:tt)*] [$($s:tt)*] [$($k:tt)*]
        ! $f:ident : {$t:ident}, $($rest:tt)*) => {
        $crate::ast::node::node!(
            @emit $ty $a $l [$($d)* pub $f: $t,] [$($s)* ! $f,] [$($k)* (flat $f $t)] $($rest)*);
    };
    (@emit $ty:ident $a:tt $l:tt [$($d:tt)*] [$($s:tt)*] [$($k:tt)*]
        ! $f:ident : Box<$t:ident>, $($rest:tt)*) => {
        $crate::ast::node::node!(@emit $ty $a $l
            [$($d)* pub $f: Box<$t>,] [$($s)* ! $f,] [$($k)* (one $f $t)] $($rest)*);
    };
    (@emit $ty:ident $a:tt $l:tt [$($d:tt)*] [$($s:tt)*] [$($k:tt)*]
        ! $f:ident : $t:ident, $($rest:tt)*) => {
        $crate::ast::node::node!(
            @emit $ty $a $l [$($d)* pub $f: $t,] [$($s)* ! $f,] [$($k)* (one $f $t)] $($rest)*);
    };
    (@emit $ty:ident $a:tt $l:tt [$($d:tt)*] [$($s:tt)*] [$($k:tt)*]
        ? $f:ident : Box<$t:ident>, $($rest:tt)*) => {
        $crate::ast::node::node!(@emit $ty $a $l
            [$($d)* pub $f: Option<Box<$t>>,] [$($s)* ? $f,] [$($k)* (optbox $f $t)] $($rest)*);
    };
    (@emit $ty:ident $a:tt $l:tt [$($d:tt)*] [$($s:tt)*] [$($k:tt)*]
        ? $f:ident : $t:ident, $($rest:tt)*) => {
        $crate::ast::node::node!(@emit $ty $a $l
            [$($d)* pub $f: Option<$t>,] [$($s)* ? $f,] [$($k)* (opt $f $t)] $($rest)*);
    };
    (@emit $ty:ident $a:tt $l:tt [$($d:tt)*] [$($s:tt)*] [$($k:tt)*]
        .. $f:ident : $t:ident, $($rest:tt)*) => {
        $crate::ast::node::node!(@emit $ty $a $l
            [$($d)* pub $f: Vec<$t>,] [$($s)* .. $f,] [$($k)* (list $f $t)] $($rest)*);
    };
    (@emit $ty:ident $a:tt $l:tt [$($d:tt)*] [$($s:tt)*] [$($k:tt)*]
        - $f:ident : $t:ty, $($rest:tt)*) => {
        $crate::ast::node::node!(@emit $ty $a $l [$($d)* pub $f: $t,] [$($s)*] [$($k)*] $($rest)*);
    };

    (
        @variants $ty:ident [$(#[$attr:meta])*] [$($v:ident [$($field:tt)*] $t:ident)*] $(,)?
    ) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        $(#[$attr])*
        pub enum $ty {
            $(
                #[allow(missing_docs, reason = "variants are named after GoogleSQL's parse tree")]
                $v($($field)*),
            )*
        }

        impl $crate::ast::dump::Dump for $ty {
            fn dump(&self, d: &mut $crate::ast::dump::Dumper) {
                match self {
                    $($ty::$v(inner) => $crate::ast::dump::Dump::dump(inner, d),)*
                }
            }
        }

        $crate::visit_nodes::visit_nodes!(@span_impl $ty { [$($v($t)),*] });

        impl<'a> $crate::ast::visit::Children<'a> for &'a $ty {
            fn push_children(self, out: &mut Vec<$crate::ast::visit::Node<'a>>) {
                out.push(match self {
                    $($ty::$v(inner) => $crate::ast::visit::Node::$t(inner),)*
                });
            }
        }

        $crate::ast::node::node!(@visitable $ty);
    };
    (@variants $ty:ident $attrs:tt [$($acc:tt)*] $v:ident(Box<$t:ident>), $($rest:tt)*) => {
        $crate::ast::node::node!(@variants $ty $attrs [$($acc)* $v [Box<$t>] $t] $($rest)*);
    };
    (@variants $ty:ident $attrs:tt [$($acc:tt)*] $v:ident($t:ident), $($rest:tt)*) => {
        $crate::ast::node::node!(@variants $ty $attrs [$($acc)* $v [$t] $t] $($rest)*);
    };

    (@struct $ty:ident [$(#[$attr:meta])*] [$(pub $f:ident : $t:ty,)*]) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        $(#[$attr])*
        pub struct $ty {
            $(
                #[allow(missing_docs, reason = "fields are named after GoogleSQL's parse tree")]
                pub $f: $t,
            )*
            /// The byte range of this node in the original SQL.
            pub span: $crate::error::Span,
        }
    };

    (@dump $ty:ident [] $slots:tt) => {
        $crate::ast::node::node!(@dump_impl $ty |_node| stringify!($ty), $slots);
    };
    (@dump $ty:ident [as $label:literal] $slots:tt) => {
        $crate::ast::node::node!(@dump_impl $ty |_node| $label, $slots);
    };
    (@dump $ty:ident [label $n:ident $label:expr] $slots:tt) => {
        $crate::ast::node::node!(@dump_impl $ty |$n| $label, $slots);
    };
    (@dump $ty:ident [create] $slots:tt) => {
        $crate::ast::node::node!(@dump_impl $ty |node| $crate::ast::create::create_statement_label(
            stringify!($ty), node.scope, node.is_or_replace, node.is_if_not_exists,
        ), $slots);
    };
    (@dump $ty:ident [create $scope:ident] $slots:tt) => {
        $crate::ast::node::node!(@dump_impl $ty |node| $crate::ast::create::create_statement_label(
            stringify!($ty), $crate::ast::CreateScope::$scope, node.is_or_replace,
            node.is_if_not_exists,
        ), $slots);
    };
    (@dump_impl $ty:ident |$n:ident| $label:expr, []) => {
        impl $crate::ast::dump::Dump for $ty {
            fn dump(&self, d: &mut $crate::ast::dump::Dumper) {
                let $n = self;
                d.line(&$label, self.span);
            }
        }
    };
    (@dump_impl $ty:ident |$n:ident| $label:expr, [$($mode:tt $field:ident,)+]) => {
        impl $crate::ast::dump::Dump for $ty {
            fn dump(&self, d: &mut $crate::ast::dump::Dumper) {
                let $n = self;
                d.line(&$label, self.span);
                d.child(|d| {
                    $($crate::ast::node::node!(@slot d, $mode self.$field);)+
                });
            }
        }
    };
    (@slot $d:ident, ! $child:expr) => { $crate::ast::dump::Dump::dump(&$child, $d) };
    (@slot $d:ident, ? $child:expr) => { $d.opt($child.as_ref()) };
    (@slot $d:ident, .. $children:expr) => { $d.each(&$children) };

    (@visit $ty:ident [$(($kind:ident $f:ident $t:tt))*]) => {
        impl<'a> $crate::ast::visit::Children<'a> for &'a $ty {
            #[allow(
                unused_variables,
                reason = "a node with no child slots never reaches `out`, and `expect` would \
                          go unfulfilled on every node that has one"
            )]
            fn push_children(self, out: &mut Vec<$crate::ast::visit::Node<'a>>) {
                $($crate::ast::node::node!(@push $kind out, self.$f, $t);)*
            }
        }

        impl $crate::ast::visit::NodeSpan for $ty {
            fn node_span(&self) -> $crate::error::Span {
                self.span
            }
        }

        $crate::ast::node::node!(@visitable $ty);
    };

    (@visitable $ty:ident) => {
        impl $crate::ast::visit::Visitable for $ty {
            fn as_node(&self) -> $crate::ast::visit::Node<'_> {
                $crate::ast::visit::Node::$ty(self)
            }
        }
    };

    (@push one $out:ident, $e:expr, $t:ident) => {
        $crate::visit_nodes::push_node($out, $crate::ast::visit::Node::$t(&$e))
    };
    (@push flat $out:ident, $e:expr, $t:ident) => {
        $crate::ast::visit::Children::push_children(&$e, $out)
    };
    (@push opt $out:ident, $e:expr, $t:ident) => {
        if let Some(child) = $e.as_ref() {
            $crate::visit_nodes::push_node($out, $crate::ast::visit::Node::$t(child));
        }
    };
    (@push optbox $out:ident, $e:expr, $t:ident) => {
        if let Some(child) = $e.as_deref() {
            $crate::visit_nodes::push_node($out, $crate::ast::visit::Node::$t(child));
        }
    };
    (@push list $out:ident, $e:expr, $t:ident) => {
        if !$e.is_empty() {
            $crate::visit_nodes::extend_nodes($out, $e.iter().map($crate::ast::visit::Node::$t));
        }
    };
}

pub(crate) use node;
