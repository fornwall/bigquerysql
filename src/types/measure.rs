use std::hash::{Hash, Hasher};
use std::sync::Arc;

use super::Type;

/// The result type and identity of one measure definition.
///
/// Clones preserve identity; independently constructed measures remain distinct
/// even when their result types match. This is an analysis type, not a SQL type name.
#[derive(Debug, Clone)]
pub struct MeasureType {
    result_type: Type,
    identity: Arc<()>,
}

impl MeasureType {
    /// A new measure, distinct from every other measure.
    pub fn new(result_type: Type) -> Self {
        Self {
            result_type,
            identity: Arc::new(()),
        }
    }

    /// The type aggregating the measure produces.
    pub(crate) fn result_type(&self) -> &Type {
        &self.result_type
    }
}

impl PartialEq for MeasureType {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.identity, &other.identity)
    }
}

impl Eq for MeasureType {}

impl Hash for MeasureType {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::ptr::hash(Arc::as_ptr(&self.identity), state);
    }
}

impl Type {
    pub(crate) fn contains_measure(&self) -> bool {
        self.find_composite_leaf(true, |ty| matches!(ty, Self::Measure(_)))
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn measure_identity_survives_cloning_without_merging_distinct_definitions() {
        let definition = MeasureType::new(Type::Int64);
        let measure = Type::Measure(Arc::new(definition.clone()));
        let cloned = Type::Measure(Arc::new(definition));
        let other = Type::Measure(Arc::new(MeasureType::new(Type::Int64)));
        assert_eq!(measure, cloned);
        assert!(measure.equals(&cloned));
        assert!(measure.equivalent(&cloned));
        assert_ne!(measure, other);
        assert!(!measure.equals(&other));
        assert!(!measure.equivalent(&other));
        assert_eq!(HashSet::from([measure, cloned, other]).len(), 2);
    }

    #[test]
    fn a_measure_preserves_its_result_type_in_type_names() {
        let inner = MeasureType::new(Type::Float64);
        assert_eq!(inner.result_type(), &Type::Float64);
        let measure = Type::Measure(Arc::new(inner));
        assert_eq!(measure.to_string(), "MEASURE<FLOAT64>");
        assert_eq!(measure.short_type_name(), "MEASURE<FLOAT64>");
        assert_eq!(measure.internal_type_name(), "MEASURE<DOUBLE>");
        assert_eq!(measure.debug_string(), "MEASURE<DOUBLE>");
        assert_eq!(measure.kind(), 34);
        assert!(!measure.is_composite());
        assert!(!measure.is_simple_type());
    }
}
