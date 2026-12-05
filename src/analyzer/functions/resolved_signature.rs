use super::slot::SlotKind;
use crate::function::ArgumentCardinality;
use crate::resolved::Expr;
use crate::{BuiltinFunction, Type};

pub(crate) fn matches_fixed_signature(
    function: BuiltinFunction,
    args: &[Expr],
    result: &Type,
) -> Option<bool> {
    let signatures = function.signatures();
    if signatures.is_empty() || function == BuiltinFunction::Error {
        return None;
    }
    let mut matched = false;
    for signature in signatures {
        let SlotKind::Concrete(return_type) = signature.ret.kind() else {
            return None;
        };
        let mut matches = result.equals(&return_type) && args.len() == signature.params.len();
        for (index, param) in signature.params.iter().enumerate() {
            if param.cardinality != ArgumentCardinality::Required || param.argument_name().is_some()
            {
                return None;
            }
            let SlotKind::Concrete(ty) = param.slot.kind() else {
                return None;
            };
            matches &= args.get(index).is_some_and(|arg| arg.ty().equals(&ty));
        }
        matched |= matches;
    }
    Some(matched)
}
