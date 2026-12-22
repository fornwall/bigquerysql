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
    pub fn result_type(&self) -> &Type {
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
        self.find_leaf(true, |ty| matches!(ty, Self::Measure(_)))
            .is_some()
    }
}
