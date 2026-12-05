use bigquerysql::{
    Catalog, Type,
    catalog::{
        CatalogError, Connection, Constant, Model, PropertyGraph, StoredBodyRead, Table,
        TableSnapshot, TableSnapshotReading, TableValuedFunction, UserDefinedFunction,
    },
};
use std::sync::Arc;

pub(crate) trait CatalogAnswers {
    fn unanswered(&self, path: &[&str]) -> CatalogError;

    fn resolve_external_query(
        &self,
        _connection_id: &bigquerysql::resolved::Expr,
        _query: &bigquerysql::resolved::Expr,
        _options: Option<&bigquerysql::resolved::Expr>,
    ) -> Result<Vec<bigquerysql::Column>, CatalogError> {
        Err(self.unanswered(&["EXTERNAL_QUERY"]))
    }

    fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
        Err(self.unanswered(path))
    }

    fn find_type(&self, path: &[&str]) -> Result<Type, CatalogError> {
        Err(self.unanswered(path))
    }

    fn find_constant(&self, path: &[&str]) -> Result<(Arc<dyn Constant>, usize), CatalogError> {
        Err(self.unanswered(path))
    }

    fn read_table_snapshot(
        &self,
        _snapshot: &TableSnapshot<'_>,
    ) -> Result<TableSnapshotReading, CatalogError> {
        Ok(TableSnapshotReading::NotEvaluated)
    }

    fn request_option_time_zone(&self) -> Option<bigquerysql::TimeZone> {
        None
    }

    fn evaluate_request_option(
        &self,
        _option: &bigquerysql::resolved::ResolvedOption,
    ) -> Result<Option<bigquerysql::resolved::Value>, CatalogError> {
        Ok(None)
    }

    fn evaluate_ddl_option(
        &self,
        _value: &bigquerysql::resolved::Expr,
    ) -> Result<bigquerysql::catalog::DdlOptionEvaluation, CatalogError> {
        Ok(bigquerysql::catalog::DdlOptionEvaluation::NotEvaluated)
    }

    fn materialized_view_predicate(
        &self,
        _expression: &bigquerysql::resolved::Expr,
    ) -> Result<Option<bigquerysql::catalog::MaterializedViewPredicate>, CatalogError> {
        Ok(None)
    }

    fn read_stored_body(&self, _body: StoredBodyRead<'_>) -> bigquerysql::Result<()> {
        Ok(())
    }
}

pub(crate) struct StubCatalog<T>(pub(crate) T);

macro_rules! always_unanswered {
    ($($method:ident, $found:ty;)*) => {
        $(
            fn $method(&self, path: &[&str]) -> Result<$found, CatalogError> {
                Err(self.0.unanswered(path))
            }
        )*
    };
}

impl<T: CatalogAnswers> Catalog for StubCatalog<T> {
    fn resolve_external_query(
        &self,
        connection_id: &bigquerysql::resolved::Expr,
        query: &bigquerysql::resolved::Expr,
        options: Option<&bigquerysql::resolved::Expr>,
    ) -> Result<Vec<bigquerysql::Column>, CatalogError> {
        self.0.resolve_external_query(connection_id, query, options)
    }

    always_unanswered! {
        find_table_valued_function, Arc<dyn TableValuedFunction>;
        find_model, Arc<dyn Model>;
        find_connection, Arc<dyn Connection>;
        find_function, Arc<dyn UserDefinedFunction>;
        find_property_graph, Arc<dyn PropertyGraph>;
    }

    fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
        self.0.find_table(path)
    }

    fn find_type(&self, path: &[&str]) -> Result<Type, CatalogError> {
        self.0.find_type(path)
    }

    fn find_constant(&self, path: &[&str]) -> Result<(Arc<dyn Constant>, usize), CatalogError> {
        self.0.find_constant(path)
    }
    fn read_table_snapshot(
        &self,
        snapshot: &TableSnapshot<'_>,
    ) -> Result<TableSnapshotReading, CatalogError> {
        self.0.read_table_snapshot(snapshot)
    }

    fn request_option_time_zone(&self) -> Option<bigquerysql::TimeZone> {
        self.0.request_option_time_zone()
    }

    fn evaluate_request_option(
        &self,
        option: &bigquerysql::resolved::ResolvedOption,
    ) -> Result<Option<bigquerysql::resolved::Value>, CatalogError> {
        self.0.evaluate_request_option(option)
    }

    fn evaluate_ddl_option(
        &self,
        value: &bigquerysql::resolved::Expr,
    ) -> Result<bigquerysql::catalog::DdlOptionEvaluation, CatalogError> {
        self.0.evaluate_ddl_option(value)
    }

    fn materialized_view_predicate(
        &self,
        expression: &bigquerysql::resolved::Expr,
    ) -> Result<Option<bigquerysql::catalog::MaterializedViewPredicate>, CatalogError> {
        self.0.materialized_view_predicate(expression)
    }

    fn read_stored_body(&self, body: StoredBodyRead<'_>) -> bigquerysql::Result<()> {
        self.0.read_stored_body(body)
    }
}
