//! Stand-in project numbers for project IDs.
//!
//! BigQuery shows project numbers, not project IDs, in some messages and
//! metadata; these functions derive a stable number from the ID instead of
//! looking one up.

const FIRST: u64 = 100_000_000_000;
const TWELVE_DIGIT_NUMBERS: u64 = 900_000_000_000;

/// A twelve-digit number derived deterministically from the project ID `id`.
pub fn number(id: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in id.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    FIRST + hash % TWELVE_DIGIT_NUMBERS
}

/// `project_number:dataset.table`, with [`number`] standing in for the project.
pub fn numbered_table(project: &str, dataset: &str, table: &str) -> String {
    format!("{}:{dataset}.{table}", number(project))
}

#[cfg(test)]
mod tests {
    use super::number;

    #[test]
    fn a_project_number_is_twelve_digits_and_fixed_per_id() {
        for (id, pinned) in [
            ("p", 992_253_321_583),
            ("test", 974_686_647_077),
            ("smallquery-billing", 334_300_067_942),
            ("alpha", 709_958_787_115),
        ] {
            let spelled = number(id).to_string();
            assert_eq!(spelled.len(), 12, "{id}: {spelled}");
            assert_eq!(number(id), pinned, "{id}");
        }
    }
}
