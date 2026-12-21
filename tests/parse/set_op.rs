use bigquerysql::Span;
use bigquerysql::ast::{GqlSetOperation, SetOperation, visit::Visitable};

#[test]
fn empty_set_operation_metadata_uses_the_owning_nodes_span() {
    let span = Span::new(2, 5);
    let set_op = SetOperation {
        metadata: Vec::new(),
        inputs: Vec::new(),
        span,
    };
    let gql_set_op = GqlSetOperation {
        metadata: Vec::new(),
        inputs: Vec::new(),
        span,
    };

    assert_eq!(
        set_op.debug_string_without_snippets(""),
        "SetOperation [2-5]\n  SetOperationMetadataList [2-5]\n",
    );
    assert_eq!(
        gql_set_op.debug_string_without_snippets(""),
        "GqlSetOperation [2-5]\n  SetOperationMetadataList [2-5]\n",
    );
}
