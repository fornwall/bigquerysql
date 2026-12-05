use super::Parser;
use crate::error::{Error, Result};
use crate::stack::out_of_stack_space_parsing;

pub(crate) const MAX_RECURSION_DEPTH: usize = 128;

impl Parser<'_> {
    pub(in crate::parser) fn recurse<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        if self.depth >= MAX_RECURSION_DEPTH {
            return Err(self.too_deep());
        }
        if !self.stack.has_room() {
            return Err(out_of_stack_space_parsing());
        }
        self.depth += 1;
        let parsed = f(self);
        self.depth -= 1;
        parsed
    }

    fn too_deep(&self) -> Error {
        self.error(
            self.span(),
            format!("input nests deeper than {MAX_RECURSION_DEPTH} levels"),
        )
    }

    pub(in crate::parser) fn require_nesting_room(&self, levels: usize) -> Result<()> {
        if self.depth + levels > MAX_RECURSION_DEPTH {
            return Err(self.too_deep());
        }
        if !self.stack.has_room() {
            return Err(out_of_stack_space_parsing());
        }
        Ok(())
    }
}
