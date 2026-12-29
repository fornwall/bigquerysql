use super::fields::field_name_of;
use super::*;

/// The annotations of a field whose declaration gives only its type.
const PLAIN: &r::ColumnAnnotations = &r::ColumnAnnotations {
    collation_name: crate::types::CollationName::Unspecified,
    not_null: false,
    option_list: Vec::new(),
    child_list: Vec::new(),
    type_parameters: TypeParameters::Unspecified,
};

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

    pub(super) fn of(column: &'a r::ColumnDefinition) -> Self {
        let annotations = column.annotations.as_ref().unwrap_or(PLAIN);
        Self::new(&column.name, &column.ty, annotations)
    }

    /// The fields of a STRUCT, or the element of an ARRAY, which goes by its array's name.
    pub(super) fn children(&self) -> impl DoubleEndedIterator<Item = DeclaredField<'a>> {
        let annotated = &self.annotations.child_list;
        let (array_path, array_name) = (self.path.clone(), self.name);
        let element = self.ty.array_element().map(|ty| DeclaredField {
            path: array_path,
            name: array_name,
            ty,
            annotations: annotated.first().unwrap_or(PLAIN),
        });
        let fields = self.ty.struct_fields().unwrap_or_default();
        let fields = fields.iter().enumerate().map(|(at, field)| {
            let name = field_name_of(field);
            DeclaredField {
                path: format!("{}.{name}", self.path).into(),
                name,
                ty: &field.ty,
                annotations: annotated.get(at).unwrap_or(PLAIN),
            }
        });
        element.into_iter().chain(fields)
    }
}

/// `column` and the fields nested in it, each before its own.
pub(super) fn declared_fields(
    column: &r::ColumnDefinition,
) -> impl Iterator<Item = DeclaredField<'_>> {
    let mut stack = vec![DeclaredField::of(column)];
    std::iter::from_fn(move || {
        let field = stack.pop()?;
        stack.extend(field.children().rev());
        Some(field)
    })
}
