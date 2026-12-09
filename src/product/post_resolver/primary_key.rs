use super::constraints::{Key, keys};
use super::*;

pub(super) fn primary_key_shape(stmt: &r::Statement) -> Result<()> {
    let keys = keys(stmt);
    if keys.iter().any(|key| key.closes_the_scan()) {
        return Ok(());
    }
    for key in keys {
        let Key::Primary(key) = key else {
            continue;
        };
        if !key.constraint_name.is_empty() {
            return reject(NAMED_PRIMARY_KEY);
        }
        if key.column_offset_list.is_empty() {
            return reject(EMPTY_PRIMARY_KEY);
        }
    }
    Ok(())
}

const NAMED_PRIMARY_KEY: &str = "Named primary key constraint is not supported.";
const EMPTY_PRIMARY_KEY: &str = "Primary key constraints must at least have one column.";
