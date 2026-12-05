use bigquerysql::{
    catalog::{CatalogFunctionOptions, UserDefinedFunction, UserDefinedFunctionSignature},
    resolved::FunctionKind,
};

#[derive(Debug)]
pub(crate) struct StubFunction {
    name_path: Vec<String>,
    kind: FunctionKind,
    signatures: Vec<UserDefinedFunctionSignature>,
    volatile: bool,
    options: Option<CatalogFunctionOptions>,
}

impl StubFunction {
    pub(crate) fn new<'a>(
        name_path: impl IntoIterator<Item = &'a str>,
        signatures: Vec<UserDefinedFunctionSignature>,
    ) -> Self {
        Self {
            name_path: name_path.into_iter().map(str::to_string).collect(),
            kind: FunctionKind::Scalar,
            signatures,
            volatile: false,
            options: None,
        }
    }

    pub(crate) fn renamed<'a>(mut self, name_path: impl IntoIterator<Item = &'a str>) -> Self {
        self.name_path = name_path.into_iter().map(str::to_string).collect();
        self
    }

    pub(crate) fn aggregate(mut self) -> Self {
        self.kind = FunctionKind::Aggregate;
        self
    }

    pub(crate) fn analytic(mut self) -> Self {
        self.kind = FunctionKind::Analytic;
        self
    }

    pub(crate) fn catalog_function(mut self, options: CatalogFunctionOptions) -> Self {
        self.options = Some(options);
        self
    }

    pub(crate) fn volatile(mut self, volatile: bool) -> Self {
        self.volatile = volatile;
        self
    }
}

impl UserDefinedFunction for StubFunction {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn name_path(&self) -> &[String] {
        &self.name_path
    }

    fn kind(&self) -> FunctionKind {
        self.kind
    }

    fn signatures(&self) -> &[UserDefinedFunctionSignature] {
        &self.signatures
    }

    fn is_volatile(&self) -> bool {
        self.volatile
    }

    fn catalog_function_options(&self) -> Option<CatalogFunctionOptions> {
        self.options
    }
}
