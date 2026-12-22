use super::fields::field_name_of;
use super::*;

/// A declared column or a field nested in it, with what the declaration says about it.
pub(super) struct DeclaredField<'a> {
    pub(super) path: Cow<'a, str>,
    pub(super) name: &'a str,
    pub(super) ty: &'a Type,
    pub(super) annotations: &'a r::ColumnAnnotations,
}

impl<'a> DeclaredField<'a> {
    pub(super) fn new(name: &'a str, ty: &'a Type, annotations: &'a r::ColumnAnnotations) -> Self {
        DeclaredField {
            path: name.into(),
            name,
            ty,
            annotations,
        }
    }

    /// A column whose declaration says more than its type.
    pub(super) fn of(column: &'a r::ColumnDefinition) -> Option<Self> {
        let annotations = column.annotations.as_ref()?;
        Some(Self::new(&column.name, &column.ty, annotations))
    }

    /// The fields of a STRUCT, or the element of an ARRAY, which goes by its array's name.
    pub(super) fn children(&self) -> impl DoubleEndedIterator<Item = DeclaredField<'a>> {
        let children = self.annotations.child_list.iter().enumerate();
        children.filter_map(|(at, annotations)| {
            let (path, name, ty) = match self.ty {
                Type::Struct(fields) => {
                    let field = fields.get(at)?;
                    let name = field_name_of(field);
                    (format!("{}.{name}", self.path).into(), name, &field.ty)
                }
                Type::Array(element) => (self.path.clone(), self.name, &**element),
                _ => return None,
            };
            Some(DeclaredField {
                path,
                name,
                ty,
                annotations,
            })
        })
    }
}

/// `column` and the fields nested in it, each before its own.
pub(super) fn declared_fields(
    column: &r::ColumnDefinition,
) -> impl Iterator<Item = DeclaredField<'_>> {
    let mut stack = Vec::from_iter(DeclaredField::of(column));
    std::iter::from_fn(move || {
        let field = stack.pop()?;
        stack.extend(field.children().rev());
        Some(field)
    })
}
