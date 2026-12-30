use super::Type;
use crate::resolved::Expr;

/// One measure: the type that aggregating it produces and, if known, how it is aggregated.
///
/// Two [`Type::Measure`]s are equal if they share it; measures that are constructed independently
/// remain distinct even when their result types match. This is an analysis type, not a SQL type name.
#[derive(Debug)]
pub struct MeasureType {
    result_type: Type,
    definition: Option<MeasureDefinition>,
}

/// What `AGG` computes from the values of a measure.
///
/// A value is a `STRUCT` of the key of an element of a graph and of the properties that the
/// measure reads. Only an outer join of a query makes it NULL, and `AGG` leaves it out then.
#[derive(Debug, Clone)]
pub struct MeasureDefinition {
    /// The type of a value: the fields of the key, then those of the properties.
    pub value_type: Type,
    /// How many fields the key has.
    pub key_len: usize,
    /// The aggregation, which names the properties in `CatalogColumnRef`s. Each of its calls
    /// counts the elements with one key once.
    pub expr: Expr,
}

impl MeasureType {
    /// A new measure without a definition, distinct from every other measure.
    pub fn new(result_type: Type) -> Self {
        Self {
            result_type,
            definition: None,
        }
    }

    /// A new measure, distinct even from others with this definition.
    pub fn defined_by(definition: MeasureDefinition) -> Self {
        Self {
            result_type: definition.expr.ty().clone(),
            definition: Some(definition),
        }
    }

    /// The type aggregating the measure produces.
    pub fn result_type(&self) -> &Type {
        &self.result_type
    }

    /// The definition of a measure that `GRAPH_EXPAND` returns.
    pub fn definition(&self) -> Option<&MeasureDefinition> {
        self.definition.as_ref()
    }
}

impl Type {
    pub(crate) fn contains_measure(&self) -> bool {
        self.find_leaf(true, &mut |ty| matches!(ty, Self::Measure(_)))
            .is_some()
    }
}
