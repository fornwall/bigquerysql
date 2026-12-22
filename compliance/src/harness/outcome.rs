//! What a tier's answer for a corpus case counts as.

use std::collections::BTreeMap;

use bigquerysql::dialect::ErrorExt as _;
use bigquerysql::{Error, ErrorKind};

use crate::corpus::format::{Expected, split_position};
use crate::feature::Feature;
use crate::harness::status::{Row, Rows, one_line, truncated};

/// What a case that does not match its recording counts as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// A pass, because BigQuery's own answer replaces the recorded one.
    Override,
    /// A failure for bigquerysql to fix.
    Library,
    /// A failure this harness lacks a catalog object, a driver setting or evidence to settle.
    Harness,
    /// Ignored, because the recording does not apply to BigQuery and nothing replaces it.
    Inapplicable,
}

macro_rules! reasons {
    ($($name:ident: $kind:ident, $label:literal;)*) => {
        /// Why a case does not match its recording.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Reason {
            $($name,)*
        }

        impl Reason {
            pub fn kind(self) -> Kind {
                match self {
                    $(Reason::$name => Kind::$kind,)*
                }
            }

            pub fn label(self) -> &'static str {
                match self {
                    $(Reason::$name => $label,)*
                }
            }
        }
    };
}

reasons! {
    NotUtf8: Inapplicable, "input is not valid UTF-8";
    NoExpectedOutput: Inapplicable, "no expected output recorded";
    ForeignCatalog: Inapplicable, "recorded against another catalog (use_database)";
    ReservedKeywordBigQueryLacks: Inapplicable,
        "recorded with a keyword reserved that BigQuery does not reserve";
    InapplicableConfiguration: Inapplicable,
        "recorded with an analyzer configuration BigQuery does not expose";
    TypeBigQueryLacks: Inapplicable, "names a type BigQuery does not have";
    CatalogObjectTypeBigQueryLacks: Inapplicable,
        "recorded over a sample-catalog object typed with something BigQuery does not have";
    CatalogObjectCapabilityBigQueryLacks: Inapplicable,
        "recorded over a sample-catalog object with a catalog capability BigQuery has no \
         counterpart for";

    UnmodelledContext: Harness, "needs analyzer context we cannot set";
    DdlPseudoColumns: Harness, "recorded with a DDL pseudo-column callback";
    SharedColumnIdSequence: Harness, "recorded with a shared column-id sequence";
    CatalogGap: Harness, "catalog fixture does not model the table";
    PropertyGraphGap: Harness, "catalog fixture does not model the property graph";
    TableValuedFunctionGap: Harness, "catalog fixture does not model the table-valued function";
    FunctionGap: Harness, "catalog fixture does not model the sample catalog's function";
    TypeGap: Harness, "catalog fixture does not model the sample catalog's type";
    ModelGap: Harness, "catalog fixture does not model the sample catalog's model";
    ConnectionGap: Harness, "catalog fixture does not model the sample catalog's connection";
    UnverifiedExpectation: Harness, "unverified against real BigQuery";
    GooglesqlFrontendUnasked: Harness, "googlesql-frontend not asked, and its answer is free";

    Unsupported: Library, "Unsupported (not implemented yet)";
    UnsupportedInvalidSql: Library,
        "Unsupported, but an error is expected (nothing to implement)";
    NotATableName: Library, "Table not found, for a name the sample catalog has no table of";
    WrongTree: Library, "wrong tree";
    NoTree: Library, "tree expected, we errored";
    NoSyntaxError: Library, "error expected, we parsed";
    NoError: Library, "error expected, we resolved";
    WrongErrorMessage: Library, "wrong error message (position matches)";
    WrongErrorPosition: Library, "wrong error position (message matches)";
    WrongError: Library, "wrong error (message and position)";
    BigQueryDiverges: Library, "diverges from real BigQuery";

    ConfigurationBigQueryLacks: Override, "recorded under a configuration BigQuery lacks";
    FeatureOffBigQueryHasIt: Override, "recorded with a feature off that BigQuery has";
    FeatureOnBigQueryLacksIt: Override, "recorded with a feature on that BigQuery lacks";
    ProductModeInternal: Override,
        "recorded under PRODUCT_INTERNAL (BigQuery is PRODUCT_EXTERNAL)";
    BigQuerySyntaxError: Override,
        "BigQuery's own syntax error (data/analyzer/bigquery_syntax_verified.txt)";
    ParserSettings: Override, "recorded under parser settings BigQuery does not have";
}

impl Reason {
    /// Whether our answer and the expected one were compared and differ.
    pub fn is_comparison(self) -> bool {
        use Reason::*;
        matches!(
            self,
            WrongTree
                | SharedColumnIdSequence
                | NoTree
                | NoError
                | WrongErrorMessage
                | WrongErrorPosition
                | WrongError
        )
    }

    /// The reason a recording under the other setting of `feature` than BigQuery's differs.
    pub fn for_feature(feature: &Feature) -> Reason {
        if feature.enabled {
            Reason::FeatureOffBigQueryHasIt
        } else {
            Reason::FeatureOnBigQueryLacksIt
        }
    }
}

#[derive(Debug, Clone)]
pub struct Evaluation {
    /// Why the case does not match its recording, if it does not.
    pub reason: Option<Reason>,
    pub expected: String,
    pub actual: String,
}

pub type Evaluations = BTreeMap<String, Evaluation>;

const MAX_FAILURE_REASON: usize = 200;

impl Evaluation {
    /// Compares our answer with the expected one. `no_error` is what an answer without an error
    /// counts as where one is expected, and the text it is reported as.
    pub fn new(
        answer: Result<String, Error>,
        expected: &Expected,
        no_error: (Reason, &str),
    ) -> Evaluation {
        let (reason, actual) = match (answer, expected) {
            (Ok(tree), Expected::Tree(want)) => {
                let tree = tree.trim_end_matches('\n');
                ((tree != want).then_some(Reason::WrongTree), tree.to_owned())
            }
            (Ok(_), Expected::Error(_)) => (Some(no_error.0), no_error.1.to_owned()),
            (Err(e), expected) if e.kind() == ErrorKind::Unsupported => (
                Some(match expected {
                    Expected::Tree(_) => Reason::Unsupported,
                    Expected::Error(_) => Reason::UnsupportedInvalidSql,
                }),
                format!("Unsupported: {}", e.message()),
            ),
            (Err(e), Expected::Tree(_)) => (Some(Reason::NoTree), e.upstream_string()),
            (Err(e), Expected::Error(want)) => {
                let ours = e.upstream_string();
                let (message, position) = split_position(&ours);
                let (want_message, want_position) = split_position(want);
                let reason = match (message == want_message, position == want_position) {
                    (true, true) => None,
                    (true, false) => Some(Reason::WrongErrorPosition),
                    (false, true) => Some(Reason::WrongErrorMessage),
                    (false, false) => Some(Reason::WrongError),
                };
                (reason, ours)
            }
        };
        Evaluation {
            reason,
            expected: expected.text().to_owned(),
            actual,
        }
    }

    /// The kind of a case that does not match its recording.
    pub fn kind(&self) -> Option<Kind> {
        self.reason.map(Reason::kind)
    }

    fn row(&self) -> Row {
        let Some(reason) = self.reason else {
            return Row::passing();
        };
        let label = reason.label();
        match reason.kind() {
            Kind::Override => Row::passing_override(),
            Kind::Inapplicable if self.actual.is_empty() => Row::ignored(label),
            Kind::Inapplicable => Row::ignored(format!("{label}: {}", self.actual)),
            Kind::Library | Kind::Harness => {
                let reason = format!("{label}: got {} (want {})", self.actual, self.expected);
                Row::failing(truncated(&one_line(reason), MAX_FAILURE_REASON))
            }
        }
    }
}

/// The status row of every case.
pub fn rows(evaluations: &Evaluations) -> Rows {
    let row = |(key, evaluation): (&String, &Evaluation)| (key.clone(), evaluation.row());
    evaluations.iter().map(row).collect()
}
