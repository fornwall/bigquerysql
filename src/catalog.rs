use crate::resolved::{ProcedureSignature, Value};
use crate::types::{Collation, StructField, Type, TypeParameterTree, TypeParameters};
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

mod failure;
pub use failure::CatalogFailure;

macro_rules! catalog_object_naming {
    ($noun:literal) => {
        fn name(&self) -> &str {
            self.name_path()
                .last()
                .expect(concat!("a ", $noun, "'s name path is never empty"))
        }

        fn full_name(&self) -> String {
            self.name_path().join(".")
        }
    };
}

macro_rules! catalog_object_identity {
    ($object:ident) => {
        impl PartialEq for dyn $object {
            fn eq(&self, other: &Self) -> bool {
                std::ptr::addr_eq(self, other)
            }
        }
    };
}

macro_rules! named_catalog_object {
    ($object:ident, $simple:ident, $noun:literal) => {
        pub trait $object: fmt::Debug + Send + Sync {
            fn as_any(&self) -> &dyn std::any::Any;

            fn name_path(&self) -> &[String];

            catalog_object_naming!($noun);
        }

        catalog_object_identity!($object);

        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct $simple {
            name_path: Vec<String>,
        }

        impl $simple {
            pub fn new(name_path: impl IntoIterator<Item = impl Into<String>>) -> Self {
                let name_path: Vec<String> = name_path.into_iter().map(Into::into).collect();
                assert!(
                    !name_path.is_empty(),
                    concat!("a ", $noun, "'s name path is never empty")
                );
                Self { name_path }
            }
        }

        impl $object for $simple {
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }

            fn name_path(&self) -> &[String] {
                &self.name_path
            }
        }
    };
}

named_catalog_object!(Model, SimpleModel, "model");
named_catalog_object!(Connection, SimpleConnection, "connection");

mod graph;
mod tvf;

pub use graph::{
    GraphEdgeTable, GraphNodeTable, GraphPropertyKind, GraphPropertyValue,
    InstalledGraphElementLabel, InstalledGraphElementTable, InstalledGraphNodeTableReference,
    InstalledGraphPropertyDeclaration, InstalledGraphPropertyDefinition, PropertyGraph,
    SimplePropertyGraph,
};
pub use tvf::{
    SimpleTableValuedFunction, TableValuedFunction, TableValuedFunctionArgument,
    TableValuedFunctionArgumentKind, TableValuedFunctionOutput, TableValuedFunctionResult,
    TableValuedFunctionSignature,
};

pub use crate::function::{
    CatalogFunctionOptions, ResolvedFunctionBody, TemplatedFunctionBody, UserDefinedArgumentInfo,
    UserDefinedArgumentType, UserDefinedFunction, UserDefinedFunctionNameOptions,
    UserDefinedFunctionSignature, WindowOrdering, WindowSupport,
};
pub use crate::product::temporary_table::{dotted_pieces, written_path_segments};

/// Supplies named objects and optional evaluation hooks to the analyzer.
///
/// Implementations own lookup policy and retain object identity through returned handles.
/// Return [`CatalogError::NotFound`] for absent objects and [`CatalogError::Failed`] for
/// lookup failures. Default lookups report absent objects; default evaluation hooks leave
/// runtime-dependent checks unevaluated.
pub trait Catalog {
    /// Resolves the output schema of an `EXTERNAL_QUERY` call; the default reports no match.
    fn resolve_external_query(
        &self,
        _connection_id: &crate::resolved::Expr,
        _query: &crate::resolved::Expr,
        _options: Option<&crate::resolved::Expr>,
    ) -> Result<Vec<Column>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Looks up a table-valued function by its identifier path.
    fn find_table_valued_function(
        &self,
        _path: &[&str],
    ) -> Result<Arc<dyn TableValuedFunction>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Looks up a model by its identifier path.
    fn find_model(&self, _path: &[&str]) -> Result<Arc<dyn Model>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Looks up a connection by its identifier path.
    fn find_connection(&self, _path: &[&str]) -> Result<Arc<dyn Connection>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Looks up a user-defined function by its identifier path.
    fn find_function(&self, _path: &[&str]) -> Result<Arc<dyn UserDefinedFunction>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Looks up a stored procedure by its identifier path.
    fn find_procedure(&self, _path: &[&str]) -> Result<Arc<dyn Procedure>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Looks up a table by its identifier path.
    fn find_table(&self, _path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Qualifies a stored SQL template's table path in its owning project.
    /// Catalogs with metadata namespaces may override their path layout here.
    fn table_path_in_project<'a>(
        &self,
        path: &[&'a str],
        project: &'a str,
    ) -> Result<Vec<&'a str>, CatalogError> {
        let mut path = crate::catalog::written_path_segments(path).into_owned();
        if path.len() == 2 {
            path.insert(0, project);
        }
        Ok(path)
    }

    /// Looks up a catalog-defined type by its identifier path.
    fn find_type(&self, _path: &[&str]) -> Result<Type, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Looks up a property graph by its identifier path.
    fn find_property_graph(&self, _path: &[&str]) -> Result<Arc<dyn PropertyGraph>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Resolves a constant prefix and returns how many path segments it consumed.
    fn find_constant(&self, _path: &[&str]) -> Result<(Arc<dyn Constant>, usize), CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Evaluates a snapshot time and, when requested, checks table availability.
    ///
    /// Storage and clock checks belong to the caller; the default leaves the request unevaluated.
    fn read_table_snapshot(
        &self,
        _snapshot: &TableSnapshot<'_>,
    ) -> Result<TableSnapshotReading, CatalogError> {
        Ok(TableSnapshotReading::NotEvaluated)
    }

    /// Supplies a time zone for request-option evaluation, if the caller has one.
    fn request_option_time_zone(&self) -> Option<crate::TimeZone> {
        None
    }

    /// Evaluates a request option, such as a CTAS encryption key; `None` leaves it unevaluated.
    fn evaluate_request_option(
        &self,
        _option: &crate::resolved::ResolvedOption,
    ) -> Result<Option<crate::resolved::Value>, CatalogError> {
        Ok(None)
    }

    /// Evaluates a computed DDL option, distinguishing no evaluation from an expression error.
    fn evaluate_ddl_option(
        &self,
        _value: &crate::resolved::Expr,
    ) -> Result<DdlOptionEvaluation, CatalogError> {
        Ok(DdlOptionEvaluation::NotEvaluated)
    }

    /// Supplies predicate evaluation and column dependencies for materialized-view checks.
    fn materialized_view_predicate(
        &self,
        _expression: &crate::resolved::Expr,
    ) -> Result<Option<MaterializedViewPredicate>, CatalogError> {
        Ok(None)
    }

    /// Supplies the caller's canonical name for a resolved table-valued function.
    fn canonical_table_function_name(&self, _function: &dyn TableValuedFunction) -> Option<String> {
        None
    }

    /// Supplies the caller's canonical name for a resolved table.
    fn canonical_table_name(&self, _table: &dyn Table) -> Option<String> {
        None
    }

    /// Provides a resolved view definition for checks that inspect its underlying query.
    fn resolved_view_body(
        &self,
        _table: &dyn Table,
    ) -> crate::Result<Option<std::rc::Rc<crate::Analysis>>> {
        Ok(None)
    }

    /// Checks a stored-body read when [`crate::service::StoredBodies::AsRead`] is selected.
    fn read_stored_body(&self, _body: StoredBodyRead<'_>) -> crate::Result<()> {
        Ok(())
    }

    /// Supplies a table name using the caller's project number for diagnostics.
    fn numbered_table_name(&self, _table: &dyn Table) -> Option<String> {
        None
    }
}

/// Outcome of evaluating a DDL option expression through the catalog.
#[derive(Debug, Clone, PartialEq)]
pub enum DdlOptionEvaluation {
    Evaluated(Value),
    EvaluationError(String),
    NotEvaluated,
}

fn option_evaluator_failure(error: CatalogError, evaluator: &str) -> crate::Error {
    match error {
        CatalogError::Failed(failure) => crate::Error::from_catalog_failure(None, failure),
        CatalogError::NotFound => crate::Error::catalog_failure(
            None,
            format!("{evaluator} option evaluator was not found"),
        ),
    }
}

pub(crate) fn evaluated_ddl_option(
    catalog: &dyn Catalog,
    value: &crate::resolved::Expr,
) -> crate::Result<DdlOptionEvaluation> {
    catalog
        .evaluate_ddl_option(value)
        .map_err(|error| option_evaluator_failure(error, "DDL"))
}

pub(crate) fn evaluated_request_option(
    catalog: &dyn Catalog,
    option: &crate::resolved::ResolvedOption,
) -> crate::Result<Value> {
    catalog
        .evaluate_request_option(option)
        .map_err(|error| option_evaluator_failure(error, "Request"))?
        .ok_or_else(|| {
            crate::Error::unsupported(
                "request option evaluation requires a Catalog runtime evaluator",
            )
        })
}

/// Caller-evaluated predicate information used in materialized-view validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializedViewPredicate {
    /// `None` means not folded; `Some(None)` is SQL `NULL`.
    pub value: Option<Option<bool>>,
    /// Resolved column identifiers referenced by the predicate.
    pub columns: Vec<usize>,
}

/// A stored function, view, or table-function body about to be checked as a reader.
#[derive(Debug, Clone, Copy)]
pub enum StoredBodyRead<'a> {
    Function(&'a dyn UserDefinedFunction),
    /// A table a stored body scans, which takes a level of the stored bodies' nesting.
    Table,
    /// A function a statement calls, read before the call resolves its arguments.
    CalledFunction(&'a dyn UserDefinedFunction),
    /// A table function a statement calls, read before the call resolves its arguments.
    CalledTableFunction(&'a dyn TableValuedFunction),
    View(&'a dyn Table),
    /// A view a statement's query names, read once every table it names is found.
    NamedView {
        view: &'a dyn Table,
        written_path: &'a [&'a str],
    },
    TableFunction(&'a dyn TableValuedFunction),
}

/// A `FOR SYSTEM_TIME AS OF` expression and table path offered to the catalog for evaluation.
#[derive(Debug, Clone, Copy)]
pub struct TableSnapshot<'a> {
    pub written_path: &'a str,
    pub table_path: &'a [&'a str],
    pub expression: &'a crate::resolved::Expr,
    pub as_timestamp: Option<&'a crate::resolved::Expr>,
    pub reading: SnapshotReading,
}

/// Selects time-only evaluation or evaluation together with table availability checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotReading {
    TimeOnly,
    TimeAndTable,
}

/// Whether the catalog performed the requested snapshot checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableSnapshotReading {
    NotEvaluated,
    Evaluated,
}

/// Distinguishes an absent catalog object from a failure while accessing the catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogError {
    NotFound,
    Failed(CatalogFailure),
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CatalogError::NotFound => f.write_str("not found"),
            CatalogError::Failed(failure) => fmt::Display::fmt(failure, f),
        }
    }
}

impl std::error::Error for CatalogError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NotFound => None,
            Self::Failed(failure) => Some(failure),
        }
    }
}

/// Schema and analysis-relevant metadata for a table, without row storage.
pub trait Table: fmt::Debug + Send + Sync {
    /// Exposes the concrete implementation for caller-side downcasting.
    fn as_any(&self) -> &dyn std::any::Any;

    /// Returns the table name used by resolution and diagnostics.
    fn name(&self) -> &str;

    /// Returns columns in schema order; column indexes elsewhere refer to this slice.
    fn columns(&self) -> &[Column];

    /// Returns primary-key column indexes, or `None` when no key is declared.
    fn primary_key(&self) -> Option<&[usize]>;

    /// The key a graph element table without a written KEY takes.
    fn graph_key(&self) -> Option<&[usize]> {
        self.primary_key()
    }

    fn anonymization_user_id_column_name_path(&self) -> Option<&[String]>;

    fn is_partitioned(&self) -> bool;

    fn is_external_object_table(&self) -> Option<bool> {
        None
    }

    fn vector_search_embedding(
        &self,
        _source_column: &str,
    ) -> Result<Option<VectorSearchEmbedding>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    fn change_history_enabled(&self) -> Option<bool> {
        None
    }

    fn kind(&self) -> Option<TableKind> {
        None
    }

    fn is_temporary(&self) -> bool {
        false
    }

    /// Whether rows are values of the first column's type, which a range variable binds directly.
    fn is_value_table(&self) -> bool {
        false
    }
}

catalog_object_identity!(Table);

/// Table category used by product-specific analysis checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableKind {
    BaseTable,
    External,
    Snapshot,
    View,
    Wildcard,
    InformationSchemaView,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VectorSearchEmbedding {
    pub embedding_column: String,
}

/// A typed named constant or script variable supplied by the catalog.
///
/// Its name path must be nonempty. A value may be unavailable during analysis.
pub trait Constant: fmt::Debug + Send + Sync {
    fn as_any(&self) -> &dyn std::any::Any;

    fn name_path(&self) -> &[String];

    fn ty(&self) -> &Type;

    fn value(&self) -> Option<&Value>;

    fn is_script_variable(&self) -> bool;

    catalog_object_naming!("constant");
}

pub trait Procedure: fmt::Debug + Send + Sync {
    fn as_any(&self) -> &dyn std::any::Any;
    fn name_path(&self) -> &[String];
    fn signature(&self) -> &ProcedureSignature;
}

catalog_object_identity!(Constant);

/// A catalog column with its SQL type, annotations, and write permissions.
#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub(crate) name: Arc<str>,
    pub(crate) ty: Type,
    pub(crate) type_parameters: TypeParameterTree,
    pub(crate) collation: Collation,
    pub(crate) collation_names: crate::types::CollationNameTree,
    pub(crate) is_pseudo_column: bool,
    pub(crate) is_writable_column: bool,
    can_update_unwritable_to_default: bool,
}

impl Column {
    /// Creates an ordinary writable column with no type parameters or collation.
    pub fn new(name: impl Into<Arc<str>>, ty: Type) -> Self {
        Column {
            name: name.into(),
            ty,
            type_parameters: TypeParameterTree::default(),
            collation: Collation::Unspecified,
            collation_names: crate::types::CollationNameTree::default(),
            is_pseudo_column: false,
            is_writable_column: true,
            can_update_unwritable_to_default: false,
        }
    }

    /// Creates a pseudo-column, which is excluded from ordinary star expansion.
    pub fn pseudo(name: impl Into<Arc<str>>, ty: Type) -> Self {
        Column {
            is_pseudo_column: true,
            ..Column::new(name, ty)
        }
    }

    /// Sets whether DML may write this column.
    #[must_use]
    pub fn with_writable(mut self, is_writable: bool) -> Self {
        self.is_writable_column = is_writable;
        self
    }

    /// Allows assignment of `DEFAULT` to an otherwise unwritable column during updates.
    #[must_use]
    pub fn with_update_unwritable_to_default(mut self, allowed: bool) -> Self {
        self.can_update_unwritable_to_default = allowed;
        self
    }

    pub(crate) fn can_update_unwritable_to_default(&self) -> bool {
        self.can_update_unwritable_to_default
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn ty(&self) -> &Type {
        &self.ty
    }

    pub fn type_parameter_tree(&self) -> &TypeParameterTree {
        &self.type_parameters
    }

    /// Sets scalar type parameters.
    ///
    /// # Panics
    ///
    /// Panics if the parameters are incompatible with this column's type.
    #[must_use]
    pub fn with_type_parameters(mut self, type_parameters: TypeParameters) -> Self {
        assert!(
            type_parameters.is_compatible_with(&self.ty),
            "type parameters {type_parameters:?} cannot annotate column `{}` of type {}",
            self.name,
            self.ty,
        );
        self.type_parameters.parameters = type_parameters;
        self
    }

    /// Sets nested type parameters.
    ///
    /// # Panics
    ///
    /// Panics if the parameter tree is incompatible with this column's type.
    #[must_use]
    pub fn with_type_parameter_tree(mut self, type_parameters: TypeParameterTree) -> Self {
        assert!(
            type_parameters.is_compatible_with(&self.ty),
            "type parameter tree {type_parameters:?} cannot annotate column `{}` of type {}",
            self.name,
            self.ty,
        );
        self.type_parameters = type_parameters;
        self
    }

    pub fn collation(&self) -> &Collation {
        &self.collation
    }

    pub fn collation_names(&self) -> &crate::types::CollationNameTree {
        &self.collation_names
    }

    /// Sets written collation names.
    ///
    /// # Panics
    ///
    /// Panics if the name tree is incompatible with this column's type.
    #[must_use]
    pub fn with_collation_names(mut self, names: crate::types::CollationNameTree) -> Self {
        assert!(names.is_compatible_with(&self.ty));
        self.collation_names = names;
        self
    }

    /// Sets resolved collation and derives written names from it.
    ///
    /// # Panics
    ///
    /// Panics if the collation is incompatible with this column's type.
    #[must_use]
    pub fn with_collation(mut self, collation: Collation) -> Self {
        assert!(
            collation.is_compatible_with(&self.ty),
            "collation {collation:?} cannot annotate column `{}` of type {}",
            self.name,
            self.ty,
        );
        self.collation_names = crate::types::CollationNameTree::from_collation(&collation);
        self.collation = collation;
        self
    }

    pub fn is_pseudo_column(&self) -> bool {
        self.is_pseudo_column
    }

    pub fn is_writable_column(&self) -> bool {
        self.is_writable_column
    }
}

/// An in-memory catalog for analysis without an execution engine.
///
/// Table lookup uses the final path segment, ignores ASCII case, and keeps the first
/// table registered under each name. Optional evaluation hooks retain their defaults.
#[derive(Clone, Default)]
pub struct SimpleCatalog {
    tables: Vec<Arc<SimpleTable>>,
    table_indices: HashMap<String, usize>,
    named_types: Vec<(Vec<String>, Type)>,
    // Coerced on registration, so binaries that register no graph link no graph Debug code.
    property_graphs: Vec<Arc<dyn PropertyGraph>>,
    constants: Vec<Arc<SimpleConstant>>,
    functions: Vec<Arc<dyn UserDefinedFunction>>,
    table_valued_functions: Vec<Arc<dyn TableValuedFunction>>,
    models: Vec<Arc<dyn Model>>,
    connections: Vec<Arc<dyn Connection>>,
}

impl fmt::Debug for SimpleCatalog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SimpleCatalog")
            .field("tables", &self.tables)
            .field("named_types", &self.named_types)
            .field("property_graphs", &self.property_graphs)
            .field("constants", &self.constants)
            .field("functions", &self.functions)
            .field("table_valued_functions", &self.table_valued_functions)
            .field("models", &self.models)
            .field("connections", &self.connections)
            .finish()
    }
}

impl SimpleCatalog {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_table(mut self, table: SimpleTable) -> Self {
        self.add_table(table);
        self
    }

    /// Registers a table; the first registration wins for duplicate case-insensitive names.
    pub fn add_table(&mut self, table: SimpleTable) {
        let index = self.tables.len();
        self.table_indices
            .entry(table.name.to_ascii_lowercase())
            .or_insert(index);
        self.tables.push(Arc::new(table));
    }

    #[must_use]
    pub fn with_function<F>(mut self, function: F) -> Self
    where
        F: UserDefinedFunction + 'static,
    {
        self.add_function(function);
        self
    }

    pub fn add_function<F>(&mut self, function: F)
    where
        F: UserDefinedFunction + 'static,
    {
        self.functions.push(Arc::new(function));
    }

    pub fn add_function_handle(&mut self, function: Arc<dyn UserDefinedFunction>) {
        self.functions.push(function);
    }

    #[must_use]
    pub fn with_table_valued_function<F: TableValuedFunction + 'static>(
        mut self,
        function: F,
    ) -> Self {
        self.table_valued_functions.push(Arc::new(function));
        self
    }

    #[must_use]
    pub fn with_model<M: Model + 'static>(mut self, model: M) -> Self {
        self.models.push(Arc::new(model));
        self
    }

    #[must_use]
    pub fn with_connection<C: Connection + 'static>(mut self, connection: C) -> Self {
        self.connections.push(Arc::new(connection));
        self
    }

    pub fn tables(&self) -> impl Iterator<Item = &SimpleTable> {
        self.tables.iter().map(Arc::as_ref)
    }

    #[must_use]
    pub fn with_type(
        mut self,
        name_path: impl IntoIterator<Item = impl Into<String>>,
        ty: Type,
    ) -> Self {
        let name_path: Vec<String> = name_path.into_iter().map(Into::into).collect();
        assert!(!name_path.is_empty(), "a catalog type must have a name");
        self.named_types.push((name_path, ty));
        self
    }

    #[must_use]
    pub fn with_property_graph(mut self, graph: SimplePropertyGraph) -> Self {
        self.property_graphs.push(Arc::new(graph));
        self
    }

    #[must_use]
    pub fn with_constant(mut self, constant: SimpleConstant) -> Self {
        self.constants.push(Arc::new(constant));
        self
    }
}

impl Extend<SimpleTable> for SimpleCatalog {
    fn extend<I: IntoIterator<Item = SimpleTable>>(&mut self, tables: I) {
        let tables = tables.into_iter();
        let (lower, _) = tables.size_hint();
        self.tables.reserve(lower);
        self.table_indices.reserve(lower);
        for table in tables {
            self.add_table(table);
        }
    }
}

impl FromIterator<SimpleTable> for SimpleCatalog {
    fn from_iter<I: IntoIterator<Item = SimpleTable>>(tables: I) -> Self {
        let mut catalog = SimpleCatalog::new();
        catalog.extend(tables);
        catalog
    }
}

impl Catalog for SimpleCatalog {
    fn find_table_valued_function(
        &self,
        path: &[&str],
    ) -> Result<Arc<dyn TableValuedFunction>, CatalogError> {
        find_by_name_path(&self.table_valued_functions, path, |f| f.name_path())
    }

    fn find_model(&self, path: &[&str]) -> Result<Arc<dyn Model>, CatalogError> {
        find_by_name_path(&self.models, path, |model| model.name_path())
    }

    fn find_connection(&self, path: &[&str]) -> Result<Arc<dyn Connection>, CatalogError> {
        find_by_name_path(&self.connections, path, |c| c.name_path())
    }

    fn find_function(&self, path: &[&str]) -> Result<Arc<dyn UserDefinedFunction>, CatalogError> {
        find_by_name_path(&self.functions, path, |f| f.name_path())
    }

    fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
        let Some(last) = path.last() else {
            return Err(CatalogError::NotFound);
        };
        self.table_indices
            .get(crate::ascii::lower(last).as_str())
            .and_then(|&index| self.tables.get(index))
            .map(|t| Arc::clone(t) as Arc<dyn Table>)
            .ok_or(CatalogError::NotFound)
    }

    fn find_type(&self, path: &[&str]) -> Result<Type, CatalogError> {
        self.named_types
            .iter()
            .find(|(registered, _)| path_matches(registered, path))
            .map(|(_, ty)| ty.clone())
            .ok_or(CatalogError::NotFound)
    }

    fn find_property_graph(&self, path: &[&str]) -> Result<Arc<dyn PropertyGraph>, CatalogError> {
        find_by_name_path(&self.property_graphs, path, |graph| graph.name_path())
    }

    fn find_constant(&self, path: &[&str]) -> Result<(Arc<dyn Constant>, usize), CatalogError> {
        let Some(first) = path.first() else {
            return Err(CatalogError::NotFound);
        };
        self.constants
            .iter()
            .find(|c| c.name().eq_ignore_ascii_case(first))
            .map(|c| (Arc::clone(c) as Arc<dyn Constant>, 1))
            .ok_or(CatalogError::NotFound)
    }
}

fn find_by_name_path<T: ?Sized>(
    registered: &[Arc<T>],
    path: &[&str],
    name_path: impl Fn(&T) -> &[String],
) -> Result<Arc<T>, CatalogError> {
    registered
        .iter()
        .find(|object| path_matches(name_path(object), path))
        .cloned()
        .ok_or(CatalogError::NotFound)
}

fn path_matches(registered: &[String], written: &[&str]) -> bool {
    crate::ascii::same_names(
        crate::catalog::dotted_pieces(registered.iter().map(String::as_str)),
        crate::catalog::dotted_pieces(written.iter().copied()),
    )
}

/// An owned table schema with builder methods for analysis metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct SimpleTable {
    name: String,
    columns: Vec<Column>,
    kind: TableKind,
    primary_key: Option<Vec<usize>>,
    anonymization_user_id_column_name_path: Option<Vec<String>>,
    is_partitioned: bool,
    is_external_object_table: bool,
    is_value_table: bool,
    vector_search_embeddings: Vec<(usize, usize)>,
}

impl SimpleTable {
    pub fn new(name: impl Into<String>, columns: Vec<Column>) -> Self {
        SimpleTable {
            name: name.into(),
            columns,
            kind: TableKind::BaseTable,
            primary_key: None,
            anonymization_user_id_column_name_path: None,
            is_partitioned: false,
            is_external_object_table: false,
            is_value_table: false,
            vector_search_embeddings: Vec::new(),
        }
    }

    /// Makes the first column the table's value; every later column must be a pseudo-column.
    ///
    /// # Panics
    ///
    /// Panics when the first column is missing or a pseudo-column, or a later one is not.
    #[must_use]
    pub fn value_table(mut self) -> Self {
        let Some((value, rest)) = self.columns.split_first() else {
            panic!("value table `{}` has no value column", self.name);
        };
        assert!(
            !value.is_pseudo_column() && rest.iter().all(Column::is_pseudo_column),
            "value table `{}` has exactly one non-pseudo column, and it comes first",
            self.name
        );
        self.is_value_table = true;
        self
    }

    /// Sets the table category used by product-specific analysis checks.
    #[must_use]
    pub fn with_kind(mut self, kind: TableKind) -> Self {
        self.kind = kind;
        self
    }

    #[must_use]
    pub fn partitioned(mut self) -> Self {
        self.is_partitioned = true;
        self
    }

    #[must_use]
    pub fn external_object_table(mut self) -> Self {
        self.is_external_object_table = true;
        self
    }

    #[must_use]
    pub fn with_vector_search_embedding(mut self, source: &str, embedding: &str) -> Self {
        let source = self
            .columns
            .iter()
            .position(|column| column.name().eq_ignore_ascii_case(source))
            .expect("the embedding source belongs to the table schema");
        let embedding = self
            .columns
            .iter()
            .position(|column| column.name().eq_ignore_ascii_case(embedding))
            .expect("the generated embedding belongs to the table schema");
        let ai_embed_result = Type::Struct(Arc::new(vec![
            StructField::named("result", Type::Array(Arc::new(Type::Float64))),
            StructField::named("status", Type::String),
        ]));
        assert_eq!(
            self.columns[embedding].ty(),
            &ai_embed_result,
            "a generated embedding has the AI.EMBED result schema"
        );
        self.vector_search_embeddings
            .retain(|(existing, _)| *existing != source);
        self.vector_search_embeddings.push((source, embedding));
        self
    }

    /// Declares primary-key columns by their zero-based schema indexes.
    ///
    /// # Panics
    ///
    /// Panics for an empty key, duplicate indexes, or indexes outside the schema.
    #[must_use]
    pub fn with_primary_key(mut self, offsets: Vec<usize>) -> Self {
        assert!(
            !offsets.is_empty(),
            "a stated primary key has at least one column; leave it unstated instead"
        );
        assert!(
            offsets.iter().all(|&i| i < self.columns.len()),
            "primary key offset out of range for `{}`",
            self.name
        );
        assert!(
            offsets
                .iter()
                .enumerate()
                .all(|(i, at)| !offsets[..i].contains(at)),
            "primary key names a column twice for `{}`",
            self.name
        );
        self.primary_key = Some(offsets);
        self
    }

    #[must_use]
    pub fn with_anonymization_user_id_column(self, name: impl Into<String>) -> Self {
        self.with_anonymization_user_id_column_path([name])
    }

    #[must_use]
    pub fn with_anonymization_user_id_column_path(
        mut self,
        path: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        let path = path.into_iter().map(Into::into).collect::<Vec<String>>();
        assert!(
            !path.is_empty(),
            "an anonymization user-id column path is never empty"
        );
        let first = &path[0];
        let column = self
            .columns
            .iter()
            .find(|column| column.name().eq_ignore_ascii_case(first))
            .unwrap_or_else(|| {
                panic!(
                    "anonymization user-id column `{first}` does not exist in `{}`",
                    self.name
                )
            });
        let mut ty = column.ty();
        for field_name in &path[1..] {
            let Type::Struct(fields) = ty else {
                panic!(
                    "anonymization user-id path component `{field_name}` follows non-STRUCT type \
                     {} in `{}`",
                    ty, self.name,
                );
            };
            let field = fields
                .iter()
                .find(|field| {
                    field
                        .name
                        .as_deref()
                        .is_some_and(|name| name.eq_ignore_ascii_case(field_name))
                })
                .unwrap_or_else(|| {
                    panic!(
                        "anonymization user-id field `{field_name}` does not exist in `{}`",
                        self.name
                    )
                });
            ty = &field.ty;
        }
        self.anonymization_user_id_column_name_path = Some(path);
        self
    }
}

impl Table for SimpleTable {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn columns(&self) -> &[Column] {
        &self.columns
    }

    fn primary_key(&self) -> Option<&[usize]> {
        self.primary_key.as_deref()
    }

    fn anonymization_user_id_column_name_path(&self) -> Option<&[String]> {
        self.anonymization_user_id_column_name_path.as_deref()
    }

    fn is_partitioned(&self) -> bool {
        self.is_partitioned
    }

    fn is_external_object_table(&self) -> Option<bool> {
        Some(self.is_external_object_table)
    }

    fn is_value_table(&self) -> bool {
        self.is_value_table
    }

    fn vector_search_embedding(
        &self,
        name: &str,
    ) -> Result<Option<VectorSearchEmbedding>, CatalogError> {
        let source = self
            .columns
            .iter()
            .position(|column| column.name().eq_ignore_ascii_case(name));
        Ok(self
            .vector_search_embeddings
            .iter()
            .find(|(index, _)| Some(*index) == source)
            .map(|(_, embedding)| VectorSearchEmbedding {
                embedding_column: self.columns[*embedding].name().to_owned(),
            }))
    }

    fn change_history_enabled(&self) -> Option<bool> {
        Some(false)
    }

    fn kind(&self) -> Option<TableKind> {
        Some(self.kind)
    }
}

/// An owned named constant with a known value; it is not a script variable.
#[derive(Debug, Clone, PartialEq)]
pub struct SimpleConstant {
    name_path: Vec<String>,
    ty: Type,
    value: Value,
}

impl SimpleConstant {
    pub fn new(
        name_path: impl IntoIterator<Item = impl Into<String>>,
        ty: Type,
        value: Value,
    ) -> Self {
        let name_path: Vec<String> = name_path.into_iter().map(Into::into).collect();
        assert!(
            !name_path.is_empty(),
            "a constant's name path is never empty"
        );
        SimpleConstant {
            name_path,
            ty,
            value,
        }
    }
}

impl Constant for SimpleConstant {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn name_path(&self) -> &[String] {
        &self.name_path
    }

    fn ty(&self) -> &Type {
        &self.ty
    }

    fn value(&self) -> Option<&Value> {
        Some(&self.value)
    }

    fn is_script_variable(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(name: &str, column: &str) -> SimpleTable {
        SimpleTable::new(name, vec![Column::new(column, Type::Int64)])
    }

    fn assert_first_duplicate_wins(catalog: &SimpleCatalog) {
        let found = catalog
            .find_table(&["dataset", "DUP"])
            .expect("the final path element is looked up case-insensitively");
        assert_eq!(found.name(), "Dup");
        assert_eq!(found.columns()[0].name(), "first");
    }

    #[test]
    fn every_table_construction_path_populates_the_lookup_index() {
        let mut catalog = SimpleCatalog::new().with_table(table("alpha", "a"));
        catalog.add_table(table("Beta", "b"));
        catalog.extend([table("GAMMA", "c")]);

        assert_eq!(
            catalog.tables().map(SimpleTable::name).collect::<Vec<_>>(),
            ["alpha", "Beta", "GAMMA"],
        );
        for (name, column) in [("alpha", "a"), ("BETA", "b"), ("gamma", "c")] {
            let found = catalog
                .find_table(&[name])
                .expect("builder populated index");
            assert_eq!(found.columns()[0].name(), column);
        }
        let lower = catalog.find_table(&["gamma"]).expect("lowercase lookup");
        let qualified = catalog
            .find_table(&["project", "dataset", "GaMmA"])
            .expect("qualified mixed-case lookup");
        assert!(Arc::ptr_eq(&lower, &qualified));
        let cloned = catalog.clone();
        let from_clone = cloned
            .find_table(&["GAMMA"])
            .expect("clone keeps the index");
        assert!(Arc::ptr_eq(&lower, &from_clone));
        assert!(matches!(
            catalog.find_table(&[]),
            Err(CatalogError::NotFound)
        ));
        assert!(matches!(
            catalog.find_table(&["missing"]),
            Err(CatalogError::NotFound)
        ));
    }

    #[test]
    fn duplicate_names_keep_the_first_table_for_every_bulk_builder() {
        let tables = || [table("Dup", "first"), table("dUP", "second")];

        let mut extended = SimpleCatalog::new();
        extended.extend(tables());
        assert_first_duplicate_wins(&extended);

        let collected: SimpleCatalog = tables().into_iter().collect();
        assert_first_duplicate_wins(&collected);

        let mut added = SimpleCatalog::new().with_table(table("Dup", "first"));
        added.add_table(table("dUP", "second"));
        assert_first_duplicate_wins(&added);
    }

    #[test]
    fn anonymization_user_id_metadata_retains_a_validated_name_path() {
        let plain = table("plain", "uid");
        assert_eq!(plain.anonymization_user_id_column_name_path(), None);

        let nested = SimpleTable::new(
            "private",
            vec![Column::new(
                "person",
                Type::Struct(vec![StructField::named("identifier", Type::String)].into()),
            )],
        )
        .with_anonymization_user_id_column_path(["PERSON", "IDENTIFIER"]);
        assert_eq!(
            nested.anonymization_user_id_column_name_path(),
            Some(["PERSON".to_string(), "IDENTIFIER".to_string()].as_slice()),
        );

        let top = table("private", "uid").with_anonymization_user_id_column("UID");
        assert_eq!(
            top.anonymization_user_id_column_name_path(),
            Some(["UID".to_string()].as_slice()),
        );
    }

    #[test]
    fn each_object_kind_is_its_own_qualified_case_insensitive_namespace() {
        let enum_type = Type::Enum(
            crate::types::EnumType::from_proto(
                "pkg.TestEnum",
                vec![crate::types::EnumValue::new("ZERO", 0)],
            )
            .into(),
        );
        let catalog = SimpleCatalog::new()
            .with_table(table("shared", "table_column"))
            .with_property_graph(SimplePropertyGraph::new(["dataset", "shared"]))
            .with_model(SimpleModel::new(["dataset", "shared"]))
            .with_connection(SimpleConnection::new(["dataset", "shared"]))
            .with_type(["pkg", "TestEnum"], enum_type.clone());

        let graph = catalog
            .find_property_graph(&["DATASET", "SHARED"])
            .expect("a qualified graph path is matched case-insensitively");
        assert_eq!(graph.name(), "shared");
        assert_eq!(graph.full_name(), "dataset.shared");
        let model = catalog
            .find_model(&["DATASET", "SHARED"])
            .expect("a qualified model path is matched case-insensitively");
        assert_eq!(model.name(), "shared");
        assert_eq!(model.full_name(), "dataset.shared");
        let connection = catalog
            .find_connection(&["dataset", "shared"])
            .expect("a connection lives in its own namespace, not the model one");
        assert_eq!(connection.name(), "shared");
        assert_eq!(catalog.find_type(&["PKG", "testenum"]).unwrap(), enum_type);
        assert_eq!(
            catalog.find_type(&["pkg.TestEnum"]).unwrap(),
            enum_type,
            "a quoted dotted identifier reaches the same simple catalog entry"
        );
        assert_eq!(
            catalog
                .find_table(&["shared"])
                .expect("the same spelling may name a table")
                .columns()[0]
                .name(),
            "table_column",
            "one spelling may name a table, a property graph, a model and a connection at once, \
             as upstream's Catalog gives each object type a separate namespace"
        );
        assert!(matches!(
            catalog.find_property_graph(&["shared"]),
            Err(CatalogError::NotFound)
        ));
        assert!(matches!(
            catalog.find_model(&["shared"]),
            Err(CatalogError::NotFound)
        ));
        assert!(matches!(
            catalog.find_type(&["missing"]),
            Err(CatalogError::NotFound)
        ));

        let one_component =
            SimpleCatalog::new().with_property_graph(SimplePropertyGraph::new(["catalog.aml"]));
        assert!(
            one_component
                .find_property_graph(&["catalog", "aml"])
                .is_ok()
        );
        assert!(one_component.find_property_graph(&["catalog.aml"]).is_ok());
    }

    #[test]
    fn table_and_column_collations_round_trip_without_collapsing_binary() {
        let nested = Collation::Children(
            vec![
                Collation::UndCi,
                Collation::Children(vec![Collation::named("binary")].into()),
            ]
            .into(),
        );
        let table = SimpleTable::new(
            "collated",
            vec![
                Column::new("plain", Type::String),
                Column::new("binary", Type::String).with_collation(Collation::named("binary")),
                Column::new(
                    "nested",
                    Type::Struct(
                        vec![
                            crate::types::StructField {
                                name: Some("s".into()),
                                ty: Type::String,
                            },
                            crate::types::StructField {
                                name: Some("a".into()),
                                ty: Type::Array(Arc::new(Type::String)),
                            },
                        ]
                        .into(),
                    ),
                )
                .with_collation(nested.clone()),
            ],
        );

        assert_eq!(table.columns()[0].collation(), &Collation::Unspecified);
        assert_eq!(table.columns()[1].collation(), &Collation::named("binary"));
        assert_eq!(table.columns()[2].collation(), &nested);
    }
}
