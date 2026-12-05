use std::sync::Arc;

use bigquerysql::Type;

pub mod catalog;
pub mod dump;
pub mod googlesql_frontend;
pub mod parameters;

pub(crate) fn array(inner: Type) -> Type {
    Type::Array(Arc::new(inner))
}
