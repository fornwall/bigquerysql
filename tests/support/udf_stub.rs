use bigquerysql::{
    catalog::{CatalogFunctionOptions, UserDefinedFunction, UserDefinedFunctionSignature},
    resolved::FunctionKind,
};

#[derive(Debug)]
pub(crate) struct StubFunction {
    name_path: Vec<String>,
    kind: FunctionKind,
    signature: UserDefinedFunctionSignature,
    volatile: bool,
    options: Option<CatalogFunctionOptions>,
}

impl StubFunction {
    pub(crate) fn new<'a>(
        name_path: impl IntoIterator<Item = &'a str>,
        signature: UserDefinedFunctionSignature,
    ) -> Self {
        Self {
            name_path: name_path.into_iter().map(str::to_string).collect(),
            kind: FunctionKind::Scalar,
            signature,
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
    fn name_path(&self) -> &[String] {
        &self.name_path
    }

    fn kind(&self) -> FunctionKind {
        self.kind
    }

    fn signature(&self) -> &UserDefinedFunctionSignature {
        &self.signature
    }

    fn is_volatile(&self) -> bool {
        self.volatile
    }

    fn catalog_function_options(&self) -> Option<CatalogFunctionOptions> {
        self.options
    }
}
