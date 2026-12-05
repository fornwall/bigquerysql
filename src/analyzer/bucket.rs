#[derive(Clone)]
pub(super) enum Bucket<T> {
    One(T),
    Many(Vec<T>),
}

impl<T> Bucket<T> {
    pub(super) fn as_slice(&self) -> &[T] {
        match self {
            Self::One(value) => std::slice::from_ref(value),
            Self::Many(values) => values,
        }
    }

    pub(super) fn as_mut_slice(&mut self) -> &mut [T] {
        match self {
            Self::One(value) => std::slice::from_mut(value),
            Self::Many(values) => values,
        }
    }
}

impl<T: Clone> Bucket<T> {
    pub(super) fn push(&mut self, value: T) {
        match self {
            Self::One(first) => *self = Self::Many(vec![first.clone(), value]),
            Self::Many(values) => values.push(value),
        }
    }
}
