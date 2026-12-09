//! The objects analysis resolves names against.
//!
//! Analysis asks a [`Catalog`] for each table, function, procedure, model, connection, type,
//! constant and property graph a statement names. The lookups return the object traits defined
//! here, such as [`Table`] and [`TableValuedFunction`]. [`SimpleCatalog`] is an in-memory
//! implementation for tests and small tools, built from [`SimpleTable`]s and the other
//! `Simple*` objects. To analyze against your own metadata, implement [`Catalog`] yourself,
//! as its documentation shows.

use crate::ascii::AsciiCase as _;
use crate::ascii::EqIgnoreCase as _;
use crate::resolved::{ProcedureSignature, Value};
use crate::types::{Collation, StructField, Type, TypeParameterTree, TypeParameters};
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

mod failure;
pub use failure::CatalogFailure;

macro_rules! catalog_object_naming {
    ($noun:literal) => {
        /// The last segment of the name path.
        fn name(&self) -> &str {
            self.name_path()
                .last()
                .expect(concat!("a ", $noun, "'s name path is never empty"))
        }

        /// The name path joined with dots.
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
    ($(#[$doc:meta])* $object:ident, $simple:ident, $noun:literal) => {
        $(#[$doc])*
        pub trait $object: fmt::Debug + Send + Sync {
            /// The implementation as [`Any`](std::any::Any), for downcasting a handle the
            /// resolved tree carries back to the caller's type.
            fn as_any(&self) -> &dyn std::any::Any;

            #[doc = concat!("The ", $noun, "'s full identifier path; never empty.")]
            fn name_path(&self) -> &[String];

            catalog_object_naming!($noun);
        }

        catalog_object_identity!($object);

        #[doc = concat!("A ", $noun, " known only by its name path.")]
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct $simple {
            name_path: Vec<String>,
        }

        impl $simple {
            #[doc = concat!("Creates a ", $noun, " with the given name path.")]
            ///
            /// # Panics
            ///
            /// Panics if the path is empty.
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

named_catalog_object!(
    /// A BigQuery ML model, referenced by a `MODEL` argument or an `EXPORT MODEL` statement.
    Model,
    SimpleModel,
    "model"
);
named_catalog_object!(
    /// A connection resource, referenced by a `WITH CONNECTION` clause or a `CONNECTION`
    /// argument.
    Connection,
    SimpleConnection,
    "connection"
);

mod graph;
mod tvf;

pub use graph::{
    GraphEdgeTable, GraphElementLabel, GraphElementTable, GraphNodeTable, GraphNodeTableReference,
    GraphPropertyDeclaration, GraphPropertyDefinition, GraphPropertyKind, GraphPropertyValue,
    PropertyGraph, SimplePropertyGraph,
};
pub use tvf::{
    SimpleTableValuedFunction, TableValuedFunction, TableValuedFunctionArgument,
    TableValuedFunctionArgumentKind, TableValuedFunctionOutput, TableValuedFunctionResult,
    TableValuedFunctionSignature,
};

pub use crate::function::{
    CatalogFunctionOptions, FunctionNameInErrors, ResolvedFunctionBody, TemplatedFunctionBody,
    UserDefinedArgumentInfo, UserDefinedArgumentType, UserDefinedFunction,
    UserDefinedFunctionSignature, WindowOrdering, WindowSupport,
};
pub use crate::product::temporary_table::written_path_segments;

/// The objects a statement may name, as analysis looks them up.
///
/// Analysis asks the catalog for tables and views, user-defined and table-valued functions,
/// procedures, models, connections, named types, constants and property graphs, each by the
/// identifier path written in the SQL: `["shop", "orders"]` for `shop.orders`, and
/// `["shop.orders"]` for `` `shop.orders` ``. A lookup returns [`CatalogError::NotFound`] when
/// nothing has that name, which analysis reports as the "not found" error BigQuery reports,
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
/// where `as_any` downcasts them back to your types:
///
/// ```
/// use std::any::Any;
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
///     fn as_any(&self) -> &dyn Any {
///         self
///     }
///     fn name(&self) -> &str {
///         &self.name
///     }
///     fn columns(&self) -> &[Column] {
///         &self.columns
///     }
///     fn primary_key(&self) -> Option<&[usize]> {
///         None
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
/// let table = scan.table.as_any().downcast_ref::<StoredTable>().unwrap();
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

    /// Finds the constant or script variable named by a prefix of `path`, returning it with
    /// the number of segments that prefix spans, between one and the path's length.
    ///
    /// Analysis reads any remaining segments as field accesses on the constant's value.
    fn find_constant(&self, _path: &[&str]) -> Result<(Arc<dyn Constant>, usize), CatalogError> {
        Err(CatalogError::NotFound)
    }

    /// Evaluates a `FOR SYSTEM_TIME AS OF` expression and, when
    /// [`SnapshotChecks::TimeAndTable`] asks for it, checks that the table existed then.
    ///
    /// Analysis has no clock or storage, so these checks belong to the caller; return `Err` to
    /// reject the read. The default leaves the snapshot unevaluated.
    fn read_table_snapshot(
        &self,
        _snapshot: &TableSnapshot<'_>,
    ) -> Result<SnapshotEvaluation, CatalogError> {
        Ok(SnapshotEvaluation::NotEvaluated)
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
        _option: &crate::resolved::ResolvedOption,
    ) -> Result<Option<crate::resolved::Value>, CatalogError> {
        Ok(None)
    }

    /// Evaluates a DDL option value that is not a literal, such as an expression over
    /// `CURRENT_TIMESTAMP()`. The default leaves it unevaluated.
    fn evaluate_ddl_option(
        &self,
        _value: &crate::resolved::Expr,
    ) -> Result<DdlOptionEvaluation, CatalogError> {
        Ok(DdlOptionEvaluation::NotEvaluated)
    }

    /// Evaluates a filter predicate in a materialized view's query. `None` makes analysis fold
    /// the predicate itself, which succeeds only for constants.
    fn materialized_view_predicate(
        &self,
        _expression: &crate::resolved::Expr,
    ) -> Result<Option<MaterializedViewPredicate>, CatalogError> {
        Ok(None)
    }

    /// The fully qualified name that identifies a table-valued function in materialized view
    /// diagnostics; `None` uses its name path.
    fn canonical_table_function_name(&self, _function: &dyn TableValuedFunction) -> Option<String> {
        None
    }

    /// The fully qualified name that identifies a table, so materialized view checks recognize
    /// two references to it as the same source; `None` compares handles instead.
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
        /// The view's path as written in the statement.
        written_path: &'a [&'a str],
    },
    /// A table-valued function the analyzed statement calls, checked after resolution.
    TableFunction(&'a dyn TableValuedFunction),
}

/// A `FOR SYSTEM_TIME AS OF` expression and table path offered to
/// [`Catalog::read_table_snapshot`].
#[derive(Debug, Clone, Copy)]
pub struct TableSnapshot<'a> {
    /// The table path as written, for diagnostics.
    pub written_path: &'a str,
    /// The table's identifier path, as [`Catalog::find_table`] receives it.
    pub table_path: &'a [&'a str],
    /// The resolved `AS OF` expression.
    pub expression: &'a crate::resolved::Expr,
    /// The expression cast to `TIMESTAMP`, or `None` when no explicit cast allows it.
    pub as_timestamp: Option<&'a crate::resolved::Expr>,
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

/// Whether [`Catalog::read_table_snapshot`] performed the requested checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotEvaluation {
    /// The catalog did not evaluate the snapshot.
    NotEvaluated,
    /// The catalog evaluated the snapshot and found it valid.
    Evaluated,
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
pub trait Table: fmt::Debug + Send + Sync {
    /// Returns `self`, so a caller can downcast to its own type.
    fn as_any(&self) -> &dyn std::any::Any;

    /// The table's name, as the resolved tree and error messages show it.
    fn name(&self) -> &str;

    /// The columns in schema order; column indexes elsewhere refer to this slice.
    fn columns(&self) -> &[Column];

    /// The indexes of the primary key's columns, or `None` when the table has none.
    fn primary_key(&self) -> Option<&[usize]>;

    /// The key a graph element table without a written KEY takes.
    fn graph_key(&self) -> Option<&[usize]> {
        self.primary_key()
    }

    /// The path to the privacy unit (user-id) column, starting with a top-level column and
    /// continuing through `STRUCT` fields, for differential privacy and aggregation threshold
    /// queries; `None` when the table has no privacy policy.
    fn anonymization_user_id_column_name_path(&self) -> Option<&[String]>;

    /// Whether the table is partitioned, which decides whether a `CREATE TABLE` that is
    /// `LIKE`, clones or copies this table may set partitioning options.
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

catalog_object_identity!(Table);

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

/// A typed named constant or script variable supplied by the catalog.
///
/// Its name path must be nonempty. A value may be unavailable during analysis.
pub trait Constant: fmt::Debug + Send + Sync {
    /// Returns `self`, so a caller can downcast to its own type.
    fn as_any(&self) -> &dyn std::any::Any;

    /// The constant's full identifier path.
    fn name_path(&self) -> &[String];

    /// The constant's SQL type.
    fn ty(&self) -> &Type;

    /// The value, or `None` when it is unknown during analysis.
    fn value(&self) -> Option<&Value>;

    /// Whether this is a script variable declared with `DECLARE`, which stored bodies may
    /// not reference.
    fn is_script_variable(&self) -> bool;

    catalog_object_naming!("constant");
}

/// A stored procedure that a `CALL` statement invokes.
pub trait Procedure: fmt::Debug + Send + Sync {
    /// Returns `self`, so a caller can downcast to its own type.
    fn as_any(&self) -> &dyn std::any::Any;
    /// The procedure's full identifier path.
    fn name_path(&self) -> &[String];
    /// The parameters a `CALL` must supply, with their modes and types.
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

    /// The column's resolved collation.
    pub fn collation(&self) -> &Collation {
        &self.collation
    }

    /// The collation names as written for the column, arranged like the type.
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
/// of tables whose names differ only in case, the first one added is found. A constant is
/// found by the last segment of its name path, matched against the first segment written.
/// Other objects are found by their whole name path, ignoring ASCII case, with `` `a.b` ``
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

    fn push_table(&mut self, table: SimpleTable) {
        let index = self.tables.len();
        self.table_indices
            .entry(table.name.to_lower())
            .or_insert(index);
        self.tables.push(Arc::new(table));
    }

    /// Adds a user-defined function; the first function added wins among equal names.
    ///
    /// A [`SimpleFunction`] describes a function by its signatures, as its documentation
    /// shows; implement [`UserDefinedFunction`] to describe more, such as a SQL function's
    /// body.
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

    /// Adds a model.
    #[must_use]
    pub fn with_model<M: Model + 'static>(mut self, model: M) -> Self {
        self.models.push(Arc::new(model));
        self
    }

    /// Adds a connection.
    #[must_use]
    pub fn with_connection<C: Connection + 'static>(mut self, connection: C) -> Self {
        self.connections.push(Arc::new(connection));
        self
    }

    /// The tables, in the order they were added.
    pub fn tables(&self) -> impl Iterator<Item = &SimpleTable> {
        self.tables.iter().map(Arc::as_ref)
    }

    /// Adds a named type, such as a proto or enum type, that SQL can reference by its path.
    ///
    /// # Panics
    ///
    /// Panics if the path is empty.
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

    /// Adds a property graph.
    #[must_use]
    pub fn with_property_graph(mut self, graph: SimplePropertyGraph) -> Self {
        self.property_graphs.push(Arc::new(graph));
        self
    }

    /// Adds a constant, found by the last segment of its name path matched against the first
    /// segment written in the SQL, ignoring ASCII case.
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
            self.push_table(table);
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
            .find(|c| c.name().eq_ignore_case(first))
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
        crate::product::temporary_table::dotted_pieces(registered.iter().map(String::as_str)),
        crate::product::temporary_table::dotted_pieces(written.iter().copied()),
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
    /// Creates an unpartitioned base table with the given columns and no primary key.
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
            .columns
            .iter()
            .position(|column| column.name().eq_ignore_case(source))
            .expect("the embedding source belongs to the table schema");
        let embedding = self
            .columns
            .iter()
            .position(|column| column.name().eq_ignore_case(embedding))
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

    /// Sets a top-level column as the privacy unit column, as
    /// [`with_anonymization_user_id_column_path`](Self::with_anonymization_user_id_column_path)
    /// does.
    #[must_use]
    pub fn with_anonymization_user_id_column(self, name: impl Into<String>) -> Self {
        self.with_anonymization_user_id_column_path([name])
    }

    /// Sets the privacy unit column: a top-level column followed by `STRUCT` field names.
    /// Names match ignoring ASCII case.
    ///
    /// # Panics
    ///
    /// Panics if the path is empty or does not name a column or a nested field.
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
            .find(|column| column.name().eq_ignore_case(first))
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
                        .is_some_and(|name| name.eq_ignore_case(field_name))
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
            .position(|column| column.name().eq_ignore_case(name));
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
    /// Creates a constant with a known value.
    ///
    /// # Panics
    ///
    /// Panics if the name path is empty.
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

/// A user-defined function known by its name, kind and signatures alone, such as a JavaScript
/// UDF.
///
/// Calls to it are matched against its signatures and checked as BigQuery checks calls to any
/// routine. Some checks of calls to a SQL function look into its body, which analysis cannot
/// see here; to provide the body, implement [`UserDefinedFunction`] instead.
///
/// ```
/// use bigquerysql::catalog::{SimpleFunction, UserDefinedArgumentInfo, UserDefinedFunctionSignature};
/// use bigquerysql::resolved::FunctionKind;
/// use bigquerysql::{SimpleCatalog, Type, analyze};
///
/// let add_tax = SimpleFunction::new(
///     ["shop", "add_tax"],
///     FunctionKind::Scalar,
///     vec![UserDefinedFunctionSignature {
///         arguments: vec![UserDefinedArgumentInfo::new("amount", Type::Numeric)],
///         result_type: Type::Numeric,
///     }],
/// );
/// let catalog = SimpleCatalog::new().with_function(add_tax);
///
/// let analysis = analyze("SELECT shop.add_tax(100) AS gross", &catalog)?;
/// assert_eq!(analysis.output_columns().unwrap()[0].column.ty, Type::Numeric);
///
/// let error = analyze("SELECT shop.add_tax('free')", &catalog).unwrap_err();
/// assert!(error.message().starts_with("No matching signature for function shop.add_tax"));
/// # Ok::<(), bigquerysql::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct SimpleFunction {
    name_path: Vec<String>,
    kind: crate::resolved::FunctionKind,
    signatures: Vec<UserDefinedFunctionSignature>,
}

impl SimpleFunction {
    /// Creates a function from its name path, kind and overloads.
    ///
    /// # Panics
    ///
    /// Panics if the name path or the signature list is empty.
    pub fn new(
        name_path: impl IntoIterator<Item = impl Into<String>>,
        kind: crate::resolved::FunctionKind,
        signatures: Vec<UserDefinedFunctionSignature>,
    ) -> Self {
        let name_path: Vec<String> = name_path.into_iter().map(Into::into).collect();
        assert!(
            !name_path.is_empty(),
            "a function's name path is never empty"
        );
        assert!(
            !signatures.is_empty(),
            "a function has at least one signature"
        );
        SimpleFunction {
            name_path,
            kind,
            signatures,
        }
    }
}

impl UserDefinedFunction for SimpleFunction {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn name_path(&self) -> &[String] {
        &self.name_path
    }

    fn kind(&self) -> crate::resolved::FunctionKind {
        self.kind
    }

    fn signatures(&self) -> &[UserDefinedFunctionSignature] {
        &self.signatures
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
        let mut catalog = SimpleCatalog::new()
            .with_table(table("alpha", "a"))
            .with_table(table("Beta", "b"));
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

        let added = SimpleCatalog::new()
            .with_table(table("Dup", "first"))
            .with_table(table("dUP", "second"));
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
