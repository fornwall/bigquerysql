use crate::resolved::{ProcedureArgumentMode, ProcedureSignature};
use std::fmt;

pub trait Procedure: fmt::Debug + Send + Sync {
    fn as_any(&self) -> &dyn std::any::Any;
    fn name_path(&self) -> &[String];
    fn signature(&self) -> &ProcedureSignature;
}

pub(crate) fn argument_is_written_back(mode: ProcedureArgumentMode) -> bool {
    matches!(
        mode,
        ProcedureArgumentMode::Out | ProcedureArgumentMode::InOut
    )
}
