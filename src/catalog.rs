//! The objects analysis resolves names against.
//!
//! Analysis asks a [`Catalog`] for each table, function, procedure, model, connection, constant
//! and property graph a statement names. The lookups return the object traits defined here, such
//! as [`Table`] and [`TableValuedFunction`]. [`SimpleCatalog`] is an in-memory
//! implementation for tests and small tools, built from [`SimpleTable`]s and the other
//! `Simple*` objects. To analyze against your own metadata, implement [`Catalog`] yourself,
//! as its documentation shows.

use crate::Error;
use crate::ascii::{AsciiCase as _, EqIgnoreCase as _};
use crate::resolved::{Expr, ProcedureSignature, ResolvedOption, Value};
use crate::types::{Collation, CollationNameTree, StructField, Type, TypeParameterTree};
use std::any::Any;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

mod failure;
pub use failure::CatalogFailure;

/// The segments of the name path of an `object`, such as "a model".
///
/// # Panics
///
/// Panics if the path is empty.
fn name_path(path: impl IntoIterator<Item = impl Into<String>>, object: &str) -> Vec<String> {
    let path: Vec<String> = path.into_iter().map(Into::into).collect();
    assert!(!path.is_empty(), "{object} name path is never empty");
    path
}

macro_rules! downcast_catalog_objects {
    ($($object:ident),*) => {$(
        impl dyn $object {
            /// This object as the type `T` that the catalog returned, or `None` if it is
            /// of another type.
            pub fn downcast_ref<T: $object>(&self) -> Option<&T> {
                (self as &dyn Any).downcast_ref()
            }
        }

        /// Handles are equal when they are the same object.
        impl PartialEq for dyn $object {
            fn eq(&self, other: &Self) -> bool {
                std::ptr::addr_eq(self, other)
            }
        }
    )*};
}

downcast_catalog_objects!(Table, TableValuedFunction, UserDefinedFunction);

mod graph;
mod tvf;

pub use graph::{
    GraphEdgeTable, GraphElementLabel, GraphElementTable, GraphNodeTableReference,
    GraphPropertyDeclaration, GraphPropertyDefinition, GraphPropertyValue, PropertyGraph,
};
pub use tvf::{
    SimpleTableValuedFunction, TableValuedFunction, TableValuedFunctionArgument,
    TableValuedFunctionArgumentKind, TableValuedFunctionOutput, TableValuedFunctionResult,
    TableValuedFunctionSignature,
};

pub use crate::bigquery::temporary_table::path_segments;
pub use crate::function::{
    CatalogFunctionOptions, ResolvedFunctionBody, TemplatedFunctionBody, UserDefinedFunction,
    WindowOrdering, WindowSupport,
};

/// The objects a statement may name, as analysis looks them up.
///
/// Analysis asks the catalog for tables and views, user-defined and table-valued functions,
/// procedures, models, connections, constants and property graphs, each by the identifier path
/// written in the SQL: `["shop", "orders"]` for `shop.orders`, and `["shop.orders"]` for
/// `` `shop.orders` ``. A lookup returns [`CatalogError::NotFound`] when nothing has that name,
/// which analysis reports as the "not found" error BigQuery reports,
/// and [`CatalogError::Failed`] when the lookup itself failed, which stops analysis with an
/// [`AnalysisKind::CatalogFailure`](crate::AnalysisKind::CatalogFailure) error.
///
/// Every method has a default, so an implementation overrides only the lookups it needs:
/// lookups find nothing, and the hooks for what analysis cannot know without data or a clock,
/// such as snapshot times and computed option values, leave those checks out.
///
/// [`SimpleCatalog`] is an in-memory implementation for tests and small tools. To analyze
/// against your own metadata, implement this trait and the object traits its lookups return,
/// such as [`Table`]. The handles a lookup returns appear unchanged in the resolved tree,
/// where `downcast_ref` turns them back into your types:
///
/// ```
/// use std::collections::HashMap;
/// use std::sync::Arc;
///
/// use bigquerysql::catalog::{CatalogError, CatalogFailure, Table};
/// use bigquerysql::{AnalysisKind, Catalog, Column, ErrorKind, Type, analyze};
///
/// /// A table as your metadata store describes it.
/// #[derive(Debug)]
/// struct StoredTable {
///     name: String,
///     columns: Vec<Column>,
///     owner: String,
/// }
///
/// impl Table for StoredTable {
///     fn name(&self) -> &str {
///         &self.name
///     }
///     fn columns(&self) -> &[Column] {
///         &self.columns
///     }
///     fn primary_key(&self) -> &[usize] {
///         &[]
///     }
///     fn anonymization_user_id_column_name_path(&self) -> Option<&[String]> {
///         None
///     }
///     fn is_partitioned(&self) -> bool {
///         false
///     }
/// }
///
/// /// Tables by `dataset.table` name.
/// struct Metadata {
///     tables: HashMap<String, Arc<StoredTable>>,
/// }
///
/// impl Catalog for Metadata {
///     fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
///         // `shop.orders` and `` `shop.orders` `` name the same table.
///         let name = path.join(".");
///         if name.starts_with("archive.") {
///             return Err(CatalogError::Failed(CatalogFailure::from("the archive is offline")));
///         }
///         match self.tables.get(&name) {
///             Some(table) => Ok(table.clone()),
///             None => Err(CatalogError::NotFound),
///         }
///     }
/// }
///
/// let orders = StoredTable {
///     name: "orders".into(),
///     columns: vec![Column::new("id", Type::Int64), Column::new("total", Type::Numeric)],
///     owner: "sales".into(),
/// };
/// let catalog = Metadata {
///     tables: HashMap::from([("shop.orders".to_string(), Arc::new(orders))]),
/// };
///
/// let analysis = analyze("SELECT SUM(total) FROM shop.orders", &catalog)?;
/// let scan = analysis.table_scans().next().unwrap();
/// let table = scan.table.downcast_ref::<StoredTable>().unwrap();
/// assert_eq!(table.owner, "sales");
///
/// let missing = analyze("SELECT * FROM shop.customers", &catalog).unwrap_err();
/// assert_eq!(missing.kind(), ErrorKind::Analysis(AnalysisKind::TableNotFound));
/// assert_eq!(missing.object_path().unwrap(), ["shop", "customers"].map(Box::from));
///
/// let failed = analyze("SELECT * FROM archive.orders", &catalog).unwrap_err();
/// assert_eq!(failed.kind(), ErrorKind::Analysis(AnalysisKind::CatalogFailure));
/// assert_eq!(failed.message(), "the archive is offline");
/// # Ok::<(), bigquerysql::Error>(())
/// ```
pub trait Catalog {
    /// Computes the output columns of an `EXTERNAL_QUERY` call from its connection, query and
    /// options arguments. The default returns `NotFound`, which analysis reports as
    /// unsupported.
    fn resolve_external_query(
        &self,
        _connection_id: &Expr,
        _query: &Expr,
        _options: Option<&Expr>,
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

    /// The full name of the BigQuery ML model at an identifier path, which a `MODEL` argument
    /// or an `EXPORT MODEL` statement names.
    fn find_model(&self, _path: &[&str]) -> Result<String, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// The full name of the connection at an identifier path, which a `WITH CONNECTION` clause
    /// or a `CONNECTION` argument names; `$connection_default` stands for the default one.
    fn find_connection(&self, _path: &[&str]) -> Result<String, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Looks up a user-defined function by its identifier path.
    fn find_function(&self, _path: &[&str]) -> Result<Arc<dyn UserDefinedFunction>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Looks up a stored procedure by its identifier path.
    fn find_procedure(&self, _path: &[&str]) -> Result<Procedure, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Looks up a table by its identifier path.
    fn find_table(&self, _path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Qualifies a table path written in a templated SQL function body with the project that
    /// owns the function, before [`find_table`](Self::find_table) looks it up.
    ///
    /// The default splits dotted segments and prefixes `project` to a `dataset.table` path.
    /// Override it for a different path layout, or return `Err` to refuse the path.
    fn table_path_in_project<'a>(
        &self,
        path: &[&'a str],
        project: &'a str,
    ) -> Result<Vec<&'a str>, CatalogError> {
        let mut path = crate::catalog::path_segments(path).into_owned();
        if path.len() == 2 {
            path.insert(0, project);
        }
        Ok(path)
    }

    /// Looks up a property graph by its identifier path.
    fn find_property_graph(&self, _path: &[&str]) -> Result<Arc<PropertyGraph>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Looks up a script variable, which the first name of a path that names no column may be.
    fn find_constant(&self, _name: &str) -> Result<Arc<Constant>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Evaluates a `FOR SYSTEM_TIME AS OF` expression and, when
    /// [`SnapshotChecks::TimeAndTable`] asks for it, checks that the table existed then.
    ///
    /// Analysis has no clock or storage, so these checks belong to the caller; return `Err` to
    /// reject the read. The default checks nothing.
    fn read_table_snapshot(&self, _snapshot: &TableSnapshot<'_>) -> Result<(), CatalogError> {
        Ok(())
    }

    /// The default time zone for resolving options evaluated before analysis, overriding the
    /// one in [`AnalyzeOptions`](crate::AnalyzeOptions); `None` keeps the latter.
    fn request_option_time_zone(&self) -> Option<crate::TimeZone> {
        None
    }

    /// Evaluates an option needed before analysis, such as a `CREATE TABLE AS SELECT`
    /// encryption key. Returning `None` makes analysis report the option as unsupported.
    fn evaluate_request_option(
        &self,
        _option: &ResolvedOption,
    ) -> Result<Option<Value>, CatalogError> {
        Ok(None)
    }

    /// Evaluates a DDL option value that is not a literal, such as an expression over
    /// `CURRENT_TIMESTAMP()`. The default leaves it unevaluated.
    fn evaluate_ddl_option(&self, _value: &Expr) -> Result<DdlOptionEvaluation, CatalogError> {
        Ok(DdlOptionEvaluation::NotEvaluated)
    }

    /// Evaluates a filter predicate in a materialized view's query. `None` makes analysis fold
    /// the predicate itself, which succeeds only for constants.
    fn materialized_view_predicate(
        &self,
        _expression: &Expr,
    ) -> Result<Option<MaterializedViewPredicate>, CatalogError> {
        Ok(None)
    }

    /// The fully qualified name that identifies a table-valued function in materialized view
    /// diagnostics; `None` uses its name path.
    fn canonical_table_function_name(&self, _function: &dyn TableValuedFunction) -> Option<String> {
        None
    }

    /// The fully qualified name that identifies a table, so materialized view checks recognize
    /// two references to it as the same source; `None` uses its [name](Table::name).
    fn canonical_table_name(&self, _table: &dyn Table) -> Option<String> {
        None
    }

    /// The analysis of a view's stored query, for materialized view checks that look through
    /// views to the tables beneath them; `None` skips the view's body.
    fn resolved_view_body(
        &self,
        _table: &dyn Table,
    ) -> crate::Result<Option<std::rc::Rc<crate::Analysis>>> {
        Ok(None)
    }

    /// Lets the catalog check each stored body a statement reads: a view, a user-defined
    /// function or a table-valued function, as [`StoredBodyRead`] describes. Return `Err` to
    /// reject the statement, for example when stored bodies nest too deeply or one no longer
    /// analyzes. The default accepts every read.
    fn read_stored_body(&self, _body: StoredBodyRead<'_>) -> crate::Result<()> {
        Ok(())
    }

    /// The table's name with its project number in place of the project ID, as some BigQuery
    /// error messages show it; `None` uses the name as written.
    fn numbered_table_name(&self, _table: &dyn Table) -> Option<String> {
        None
    }
}

/// Outcome of [`Catalog::evaluate_ddl_option`].
#[derive(Debug, Clone, PartialEq)]
pub enum DdlOptionEvaluation {
    /// The expression's value.
    Evaluated(Value),
    /// Evaluation failed with this message.
    EvaluationError(String),
    /// The catalog did not evaluate the expression.
    NotEvaluated,
}

fn evaluator_failure(error: CatalogError, evaluator: &str) -> Error {
    match error {
        CatalogError::Failed(failure) => Error::from_catalog_failure(None, failure),
        CatalogError::NotFound => {
            Error::catalog_failure(None, format!("{evaluator} evaluator was not found"))
        }
    }
}

pub(crate) fn evaluated_predicate(
    catalog: &dyn Catalog,
    predicate: &Expr,
) -> crate::Result<Option<MaterializedViewPredicate>> {
    catalog
        .materialized_view_predicate(predicate)
        .map_err(|error| evaluator_failure(error, "The materialized view predicate"))
}

pub(crate) fn evaluated_ddl_option(
    catalog: &dyn Catalog,
    value: &Expr,
) -> crate::Result<DdlOptionEvaluation> {
    catalog
        .evaluate_ddl_option(value)
        .map_err(|error| evaluator_failure(error, "DDL option"))
}

pub(crate) fn evaluated_request_option(
    catalog: &dyn Catalog,
    option: &ResolvedOption,
) -> crate::Result<Value> {
    catalog
        .evaluate_request_option(option)
        .map_err(|error| evaluator_failure(error, "Request option"))?
        .ok_or_else(|| {
            Error::unsupported("request option evaluation requires a Catalog runtime evaluator")
        })
}

/// A materialized view filter predicate as [`Catalog::materialized_view_predicate`] evaluates
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializedViewPredicate {
    /// `None` means not folded; `Some(None)` is SQL `NULL`.
    pub value: Option<Option<bool>>,
    /// Resolved column identifiers referenced by the predicate.
    pub columns: Vec<usize>,
}

/// A stored body a statement reads, offered to [`Catalog::read_stored_body`].
#[derive(Debug, Clone, Copy)]
pub enum StoredBodyRead<'a> {
    /// A user-defined function the analyzed statement calls, checked after resolution.
    Function(&'a dyn UserDefinedFunction),
    /// A table a stored body scans, which takes a level of the stored bodies' nesting.
    Table,
    /// A function a statement calls, read before the call resolves its arguments.
    CalledFunction(&'a dyn UserDefinedFunction),
    /// A table function a statement calls, read before the call resolves its arguments.
    CalledTableFunction(&'a dyn TableValuedFunction),
    /// A view the analyzed statement scans, checked after resolution.
    View(&'a dyn Table),
    /// A view a statement's query names, read once every table it names is found.
    NamedView {
        /// The view's catalog handle.
        view: &'a dyn Table,
        /// The view's path in the statement.
        path: &'a [&'a str],
    },
    /// A table-valued function the analyzed statement calls, checked after resolution.
    TableFunction(&'a dyn TableValuedFunction),
}

/// A `FOR SYSTEM_TIME AS OF` expression and table path offered to
/// [`Catalog::read_table_snapshot`].
#[derive(Debug, Clone, Copy)]
pub struct TableSnapshot<'a> {
    /// The table's identifier path, as [`Catalog::find_table`] receives it.
    pub table_path: &'a [&'a str],
    /// The resolved `AS OF` expression.
    pub expression: &'a Expr,
    /// The expression cast to `TIMESTAMP`, or `None` when no explicit cast allows it.
    pub as_timestamp: Option<&'a Expr>,
    /// Which checks the analyzer asks for.
    pub checks: SnapshotChecks,
}

/// The checks [`Catalog::read_table_snapshot`] is asked to perform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotChecks {
    /// Evaluate the snapshot time only.
    TimeOnly,
    /// Evaluate the snapshot time and check that the table existed at that time.
    TimeAndTable,
}

/// The error a [`Catalog`] lookup or hook returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogError {
    /// No object has the requested name, or the hook has nothing to offer.
    NotFound,
    /// The catalog failed; analysis stops with this failure.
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

/// A table, view or other relation a statement can read: its schema and the properties
/// analysis checks, without its rows.
///
/// Where a method returns `None` for "unknown", analysis rejects the SQL that depends on the
/// answer as unsupported instead of guessing.
pub trait Table: Any + fmt::Debug + Send + Sync {
    /// The table's name, as the resolved tree and error messages show it.
    fn name(&self) -> &str;

    /// The columns in schema order; column indexes elsewhere refer to this slice.
    fn columns(&self) -> &[Column];

    /// The indexes of the primary key's columns, empty when the table has none.
    fn primary_key(&self) -> &[usize];

    /// The path to the privacy unit (user-id) column, starting with a top-level column and
    /// continuing through `STRUCT` fields, for differential privacy and aggregation threshold
    /// queries; `None` when the table has no privacy policy.
    fn anonymization_user_id_column_name_path(&self) -> Option<&[String]>;

    /// Whether the table is partitioned, which decides whether an `ALTER TABLE` of it, and a
    /// `CREATE TABLE` that is `LIKE`, clones or copies it, may set partitioning options.
    fn is_partitioned(&self) -> bool;

    /// Whether this is an object table over Cloud Storage objects, as
    /// `EXTERNAL_OBJECT_TRANSFORM` requires; `None` for unknown.
    fn is_external_object_table(&self) -> Option<bool> {
        None
    }

    /// The column holding generated embeddings for `source_column`, as `VECTOR_SEARCH`
    /// uses it; `Ok(None)` when the column has none. The default returns `NotFound`, which
    /// analysis reports as unsupported.
    fn vector_search_embedding(
        &self,
        _source_column: &str,
    ) -> Result<Option<VectorSearchEmbedding>, CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Whether the `enable_change_history` option is set, as the `CHANGES` table function
    /// requires; `None` for unknown.
    fn change_history_enabled(&self) -> Option<bool> {
        None
    }

    /// The kind of object behind the name, such as a view or a wildcard table; `None` for
    /// unknown.
    fn kind(&self) -> Option<TableKind> {
        None
    }

    /// Whether this is a temporary table of a script or session.
    fn is_temporary(&self) -> bool {
        false
    }

    /// Whether rows are values of the first column's type, which a range variable binds directly.
    fn is_value_table(&self) -> bool {
        false
    }
}

/// The kind of object a [`Table`] handle stands for, which BigQuery-specific checks consult.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableKind {
    /// A standard table stored in BigQuery.
    BaseTable,
    /// An external table over data outside BigQuery storage.
    External,
    /// A table snapshot.
    Snapshot,
    /// A logical view; its stored query is read through [`Catalog::read_stored_body`].
    View,
    /// A wildcard table such as `dataset.events_*`.
    Wildcard,
    /// An `INFORMATION_SCHEMA` view.
    InformationSchemaView,
}

/// The column holding generated embeddings for a source column, as
/// [`Table::vector_search_embedding`] reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VectorSearchEmbedding {
    /// The name of the column whose values are the generated embeddings.
    pub embedding_column: String,
}

/// A script variable, which a statement reads as a constant.
#[derive(Debug, Clone, PartialEq)]
pub struct Constant {
    /// The variable's name.
    pub name: String,
    /// The variable's SQL type.
    pub ty: Type,
    /// The value, or `None` when it is unknown during analysis.
    pub value: Option<Value>,
}

/// A stored procedure that a `CALL` statement invokes.
#[derive(Debug, Clone, PartialEq)]
pub struct Procedure {
    /// The procedure's full identifier path.
    pub name_path: Vec<String>,
    /// The parameters a `CALL` must supply, with their modes and types.
    pub signature: ProcedureSignature,
}

/// A catalog column with its SQL type, annotations, and write permissions.
#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub(crate) name: Arc<str>,
    pub(crate) ty: Type,
    pub(crate) type_parameters: TypeParameterTree,
    pub(crate) collation: Collation,
    pub(crate) collation_names: CollationNameTree,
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
            collation_names: CollationNameTree::default(),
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

    /// Whether an `UPDATE` may set this unwritable column to `DEFAULT`.
    pub(crate) fn can_update_unwritable_to_default(&self) -> bool {
        self.can_update_unwritable_to_default
    }

    /// The column name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The column's SQL type.
    pub fn ty(&self) -> &Type {
        &self.ty
    }

    /// Type parameters such as `STRING(10)` or `NUMERIC(10, 2)`, arranged like the type.
    pub fn type_parameter_tree(&self) -> &TypeParameterTree {
        &self.type_parameters
    }

    /// Sets the type parameters.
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

    /// The column's resolved collation.
    pub fn collation(&self) -> &Collation {
        &self.collation
    }

    /// The collation names as written for the column, arranged like the type.
    pub fn collation_names(&self) -> &CollationNameTree {
        &self.collation_names
    }

    /// Sets written collation names.
    ///
    /// # Panics
    ///
    /// Panics if the name tree is incompatible with this column's type.
    #[must_use]
    pub fn with_collation_names(mut self, names: CollationNameTree) -> Self {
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
        self.collation_names = CollationNameTree::from_collation(&collation);
        self.collation = collation;
        self
    }

    /// Whether this is a pseudo-column, such as `_PARTITIONTIME`, which `SELECT *` omits.
    pub fn is_pseudo_column(&self) -> bool {
        self.is_pseudo_column
    }

    /// Whether DML may write this column.
    pub fn is_writable_column(&self) -> bool {
        self.is_writable_column
    }
}

/// An in-memory [`Catalog`] for tests and small tools, built with its `with_*` methods.
///
/// A table is found by the last segment of the path written in the SQL, ignoring ASCII case,
/// so `orders`, `shop.orders` and `` `project.shop.orders` `` all find the table `orders`;
/// of tables whose names differ only in case, the first one added is found. Constants are found
/// by their name, and other objects by their whole name path, ignoring ASCII case, with `` `a.b` ``
/// matching `a.b`. Procedures are never found, and the hooks keep [`Catalog`]'s defaults.
///
/// ```
/// use bigquerysql::{Catalog, Column, SimpleCatalog, SimpleTable, Type};
///
/// let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
///     "orders",
///     vec![Column::new("id", Type::Int64), Column::new("total", Type::Numeric)],
/// ));
/// let orders = catalog.find_table(&["shop", "Orders"]).unwrap();
/// assert_eq!(orders.columns()[1].name(), "total");
/// ```
#[derive(Debug, Clone, Default)]
pub struct SimpleCatalog {
    tables: Vec<Arc<SimpleTable>>,
    table_indices: HashMap<String, usize>,
    table_aliases: Vec<(Vec<String>, usize)>,
    property_graphs: Vec<Arc<PropertyGraph>>,
    constants: Vec<Arc<Constant>>,
    functions: Vec<Arc<dyn UserDefinedFunction>>,
    table_valued_functions: Vec<Arc<dyn TableValuedFunction>>,
    models: Vec<String>,
    connections: Vec<String>,
}

impl SimpleCatalog {
    /// Creates an empty catalog.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a table; the first table added wins among names equal ignoring ASCII case.
    ///
    /// To add tables in a loop, [`extend`](Extend::extend) the catalog instead.
    #[must_use]
    pub fn with_table(mut self, table: SimpleTable) -> Self {
        self.push_table(table);
        self
    }

    /// Makes the added table named `table` answer to exactly the path `alias` too.
    ///
    /// # Panics
    ///
    /// Panics if no table of that name was added.
    #[must_use]
    pub fn with_table_alias(mut self, alias: &[&str], table: &str) -> Self {
        let index = self.table_indices[&table.to_lower()];
        let alias = alias.iter().map(|&name| name.to_owned()).collect();
        self.table_aliases.push((alias, index));
        self
    }

    fn push_table(&mut self, table: SimpleTable) {
        let index = self.tables.len();
        self.table_indices
            .entry(table.name.to_lower())
            .or_insert(index);
        self.tables.push(Arc::new(table));
    }

    /// Adds a user-defined function; the first function added wins among equal names.
    #[must_use]
    pub fn with_function<F: UserDefinedFunction + 'static>(self, function: F) -> Self {
        self.with_shared_function(Arc::new(function))
    }

    /// Adds a user-defined function the caller keeps a reference to. A call to it resolves
    /// to a [`Function`](crate::resolved::Function) holding this same `Arc`, which compares
    /// equal to it.
    #[must_use]
    pub fn with_shared_function(mut self, function: Arc<dyn UserDefinedFunction>) -> Self {
        self.functions.push(function);
        self
    }

    /// Adds a table-valued function.
    #[must_use]
    pub fn with_table_valued_function<F: TableValuedFunction + 'static>(
        mut self,
        function: F,
    ) -> Self {
        self.table_valued_functions.push(Arc::new(function));
        self
    }

    /// Adds a model by its full name, such as `dataset.model`.
    #[must_use]
    pub fn with_model(mut self, full_name: impl Into<String>) -> Self {
        self.models.push(full_name.into());
        self
    }

    /// Adds a connection by its full name.
    #[must_use]
    pub fn with_connection(mut self, full_name: impl Into<String>) -> Self {
        self.connections.push(full_name.into());
        self
    }

    /// The tables, in the order they were added.
    pub fn tables(&self) -> impl Iterator<Item = &SimpleTable> {
        self.tables.iter().map(Arc::as_ref)
    }

    /// Adds a property graph.
    #[must_use]
    pub fn with_property_graph(mut self, graph: PropertyGraph) -> Self {
        self.property_graphs.push(Arc::new(graph));
        self
    }

    /// Adds a constant.
    #[must_use]
    pub fn with_constant(mut self, constant: Constant) -> Self {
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
            self.push_table(table);
        }
    }
}

impl Catalog for SimpleCatalog {
    fn find_table_valued_function(
        &self,
        path: &[&str],
    ) -> Result<Arc<dyn TableValuedFunction>, CatalogError> {
        find_by_name_path(&self.table_valued_functions, path, |f| f.name_path())
    }

    fn find_model(&self, path: &[&str]) -> Result<String, CatalogError> {
        find_by_name_path(&self.models, path, std::slice::from_ref)
    }

    fn find_connection(&self, path: &[&str]) -> Result<String, CatalogError> {
        find_by_name_path(&self.connections, path, std::slice::from_ref)
    }

    fn find_function(&self, path: &[&str]) -> Result<Arc<dyn UserDefinedFunction>, CatalogError> {
        find_by_name_path(&self.functions, path, |f| f.name_path())
    }

    fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
        self.table_aliases
            .iter()
            .find(|(alias, _)| {
                crate::ascii::same_names(alias.iter().map(String::as_str), path.iter().copied())
            })
            .map(|(_, index)| index)
            .or_else(|| {
                let last = path.last()?;
                self.table_indices.get(crate::ascii::lower(last).as_str())
            })
            .map(|&index| Arc::clone(&self.tables[index]) as Arc<dyn Table>)
            .ok_or(CatalogError::NotFound)
    }

    fn find_property_graph(&self, path: &[&str]) -> Result<Arc<PropertyGraph>, CatalogError> {
        find_by_name_path(&self.property_graphs, path, |graph| &graph.name_path)
    }

    fn find_constant(&self, name: &str) -> Result<Arc<Constant>, CatalogError> {
        let mut constants = self.constants.iter();
        constants
            .find(|constant| constant.name.eq_ignore_case(name))
            .cloned()
            .ok_or(CatalogError::NotFound)
    }
}

fn find_by_name_path<T: Clone>(
    registered: &[T],
    path: &[&str],
    name_path: impl Fn(&T) -> &[String],
) -> Result<T, CatalogError> {
    registered
        .iter()
        .find(|object| path_matches(name_path(object), path))
        .cloned()
        .ok_or(CatalogError::NotFound)
}

fn path_matches(registered: &[String], written: &[&str]) -> bool {
    crate::ascii::same_names(
        crate::bigquery::temporary_table::dotted_pieces(registered.iter().map(String::as_str)),
        crate::bigquery::temporary_table::dotted_pieces(written.iter().copied()),
    )
}

/// An owned table schema with builder methods for analysis metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct SimpleTable {
    name: String,
    columns: Vec<Column>,
    kind: TableKind,
    primary_key: Vec<usize>,
    anonymization_user_id_column_name_path: Option<Vec<String>>,
    is_partitioned: bool,
    is_external_object_table: bool,
    is_value_table: bool,
    vector_search_embeddings: Vec<(usize, usize)>,
}

impl SimpleTable {
    /// Creates an unpartitioned base table with the given columns and no primary key.
    pub fn new(name: impl Into<String>, columns: Vec<Column>) -> Self {
        SimpleTable {
            name: name.into(),
            columns,
            kind: TableKind::BaseTable,
            primary_key: Vec::new(),
            anonymization_user_id_column_name_path: None,
            is_partitioned: false,
            is_external_object_table: false,
            is_value_table: false,
            vector_search_embeddings: Vec::new(),
        }
    }

    fn column_index(&self, name: &str) -> Option<usize> {
        self.columns
            .iter()
            .position(|column| column.name().eq_ignore_case(name))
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

    /// Sets the kind of object the table stands for; the default is [`TableKind::BaseTable`].
    #[must_use]
    pub fn with_kind(mut self, kind: TableKind) -> Self {
        self.kind = kind;
        self
    }

    /// Marks the table as partitioned.
    #[must_use]
    pub fn partitioned(mut self) -> Self {
        self.is_partitioned = true;
        self
    }

    /// Marks the table as an object table over Cloud Storage objects.
    #[must_use]
    pub fn external_object_table(mut self) -> Self {
        self.is_external_object_table = true;
        self
    }

    /// Declares that column `embedding` holds the generated embeddings of column `source`,
    /// replacing any earlier declaration for `source`. Names match ignoring ASCII case.
    ///
    /// # Panics
    ///
    /// Panics if either column is missing or `embedding` does not have the `AI.EMBED` result
    /// type, `STRUCT<result ARRAY<FLOAT64>, status STRING>`.
    #[must_use]
    pub fn with_vector_search_embedding(mut self, source: &str, embedding: &str) -> Self {
        let source = self
            .column_index(source)
            .expect("the embedding source belongs to the table schema");
        let embedding = self
            .column_index(embedding)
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
    /// Panics for duplicate indexes or indexes outside the schema.
    #[must_use]
    pub fn with_primary_key(mut self, offsets: Vec<usize>) -> Self {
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
        self.primary_key = offsets;
        self
    }

    /// Sets the privacy unit column: a top-level column followed by `STRUCT` field names.
    /// Names match ignoring ASCII case.
    ///
    /// # Panics
    ///
    /// Panics if the path is empty or does not name a column or a nested field.
    #[must_use]
    pub fn with_anonymization_user_id_column(
        mut self,
        path: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        let path = name_path(path, "an anonymization user-id column's");
        let first = &path[0];
        let column = self.column_index(first).unwrap_or_else(|| {
            panic!(
                "anonymization user-id column `{first}` does not exist in `{}`",
                self.name
            )
        });
        let mut ty = self.columns[column].ty();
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
                    let name = field.name.as_deref();
                    name.is_some_and(|name| name.eq_ignore_case(field_name))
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
    fn name(&self) -> &str {
        &self.name
    }

    fn columns(&self) -> &[Column] {
        &self.columns
    }

    fn primary_key(&self) -> &[usize] {
        &self.primary_key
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
        let source = self.column_index(name);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn table(name: &str, column: &str) -> SimpleTable {
        SimpleTable::new(name, vec![Column::new(column, Type::Int64)])
    }

    #[test]
    fn the_first_table_of_a_name_wins_however_it_was_added() {
        let mut catalog = SimpleCatalog::new().with_table(table("Dup", "first"));
        catalog.extend([table("dUP", "second"), table("other", "only")]);
        for (path, column) in [
            (["dataset", "DUP"], "first"),
            (["dataset", "Other"], "only"),
        ] {
            let found = catalog.find_table(&path).unwrap();
            assert_eq!(found.columns()[0].name(), column);
        }
        assert_eq!(catalog.tables().count(), 3);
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
        .with_anonymization_user_id_column(["PERSON", "IDENTIFIER"]);
        assert_eq!(
            nested.anonymization_user_id_column_name_path(),
            Some(["PERSON".to_string(), "IDENTIFIER".to_string()].as_slice()),
        );

        let top = table("private", "uid").with_anonymization_user_id_column(["UID"]);
        assert_eq!(
            top.anonymization_user_id_column_name_path(),
            Some(["UID".to_string()].as_slice()),
        );
    }
}
