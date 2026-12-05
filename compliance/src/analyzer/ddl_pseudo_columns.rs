#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    List,
    Callback,
    None,
}

impl Mode {
    pub fn parse(value: &str) -> Option<Mode> {
        match value {
            "" | "list" => Some(Mode::List),
            "callback" => Some(Mode::Callback),
            "none" => Some(Mode::None),
            _ => None,
        }
    }
}

const DRIVER_NAMES: [&str; 3] = [
    "Pseudo_Column_int32",
    "pseudo_column_timestamp",
    "pseudo_column_KitchenSink",
];

pub fn names_a_driver_pseudo_column(name: &str) -> bool {
    DRIVER_NAMES
        .iter()
        .any(|declared| declared.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_driver_name_is_matched_however_it_is_cased() {
        assert!(names_a_driver_pseudo_column("pseudo_column_int32"));
        assert!(names_a_driver_pseudo_column("Pseudo_Column_Int32"));
        assert!(names_a_driver_pseudo_column("pseudo_column_kitchensink"));
        assert!(!names_a_driver_pseudo_column("_partitiondate"));
        assert!(!names_a_driver_pseudo_column(""));
    }

    #[test]
    fn an_unknown_mode_is_not_a_mode() {
        assert_eq!(Mode::parse(""), Some(Mode::List));
        assert_eq!(Mode::parse("list"), Some(Mode::List));
        assert_eq!(Mode::parse("callback"), Some(Mode::Callback));
        assert_eq!(Mode::parse("none"), Some(Mode::None));
        assert_eq!(Mode::parse("nope"), None);
        assert_eq!(Mode::parse("List"), None);
    }
}
