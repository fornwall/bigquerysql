use std::error::Error as StdError;
use std::fmt;
use std::sync::Arc;

/// Why a [`Catalog`](crate::Catalog) lookup failed: a message, and optionally the caller's own
/// error, which the resulting analysis error keeps as its
/// [`catalog_cause`](crate::Error::catalog_cause).
///
/// A failure made from an error equals its clones, but not another failure made from an equal
/// error. A failure made from a message equals any other made from the same message.
#[derive(Debug, Clone)]
pub struct CatalogFailure(Arc<Failure>);

#[derive(Debug)]
struct Failure {
    message: String,
    cause: Option<Box<dyn StdError + Send + Sync>>,
}

impl CatalogFailure {
    /// A failure that keeps `error`, with `error`'s `Display` as its message.
    pub fn from_error(error: impl StdError + Send + Sync + 'static) -> Self {
        Self(Arc::new(Failure {
            message: error.to_string(),
            cause: Some(Box::new(error)),
        }))
    }

    /// The failure's message.
    pub fn message(&self) -> &str {
        &self.0.message
    }

    /// The error the failure was made from, if it was made from an error of type `E`.
    pub fn downcast_ref<E: StdError + 'static>(&self) -> Option<&E> {
        self.0.cause.as_ref()?.downcast_ref()
    }
}

impl From<String> for CatalogFailure {
    fn from(message: String) -> Self {
        Self(Arc::new(Failure {
            message,
            cause: None,
        }))
    }
}

impl From<&str> for CatalogFailure {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

impl PartialEq for CatalogFailure {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
            || (self.0.cause.is_none()
                && other.0.cause.is_none()
                && self.0.message == other.0.message)
    }
}

impl Eq for CatalogFailure {}

impl fmt::Display for CatalogFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl StdError for CatalogFailure {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.0.cause.as_deref().map(|cause| cause as _)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct Refusal(u8);

    impl fmt::Display for Refusal {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("same message")
        }
    }

    impl StdError for Refusal {}

    #[test]
    fn equal_messages_do_not_merge_caller_failures() {
        let first = CatalogFailure::from_error(Refusal(1));
        let second = CatalogFailure::from_error(Refusal(2));
        assert_eq!(first.message(), second.message());
        assert_ne!(first, second);
        assert_eq!(first.downcast_ref::<Refusal>().unwrap().0, 1);
        assert_eq!(second.downcast_ref::<Refusal>().unwrap().0, 2);
        assert_eq!(CatalogFailure::from("plain"), CatalogFailure::from("plain"));
    }

    #[test]
    fn clones_borrow_the_same_cause_after_the_original_failure_is_dropped() {
        let failure = CatalogFailure::from_error(Refusal(1));
        let clone = failure.clone();
        assert_eq!(failure, clone);
        assert!(std::ptr::eq(
            failure.downcast_ref::<Refusal>().unwrap(),
            clone.downcast_ref::<Refusal>().unwrap(),
        ));
        drop(failure);
        assert_eq!(clone.downcast_ref::<Refusal>().unwrap().0, 1);
        assert!(clone.source().unwrap().is::<Refusal>());
        assert!(clone.downcast_ref::<std::io::Error>().is_none());
        let catalog_error = crate::catalog::CatalogError::Failed(clone);
        assert!(
            catalog_error
                .source()
                .unwrap()
                .source()
                .unwrap()
                .is::<Refusal>()
        );
    }
}
