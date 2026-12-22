use crate::ascii::EqIgnoreCase as _;
use crate::bigquery::statement_type::StatementType;
use crate::bigquery::{DdlVerb, name_parts};
use crate::error::{Error, Result, Span};
use crate::resolved::CreateMode;

/// An object type of the generic `CREATE`, `ALTER` and `DROP` statements.
#[derive(Debug)]
pub(crate) struct Entity {
    pub(crate) sql: &'static str,
    create: Support,
    alter: Support,
    drop: Support,
    allows_or_replace: bool,
    allows_if_not_exists: bool,
    alter_if_exists: IfExists,
    pub(crate) alter_actions: AlterActions,
    name: NameFormat,
    /// The statement whose option values must be constant, and what its error calls the list.
    pub(crate) constant_options: Option<(DdlVerb, &'static str)>,
}

/// What BigQuery does with one statement on an entity type.
#[derive(Debug, Clone, Copy)]
enum Support {
    Supported(StatementType),
    /// Unsupported, reported at the statement.
    Unsupported,
    /// Unsupported, reported without a position once the statement resolves.
    UnsupportedOnceResolved,
    UnsupportedExploreDdl,
}

#[derive(Debug, Clone, Copy)]
enum IfExists {
    Allowed,
    NotSupported,
    DoesNotSupport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AlterActions {
    OnlySetOptions,
    SetOptionsOrSetAs,
    ExactlyOneSetOptions,
    OnlySetAs,
    /// The one `SET OPTIONS` of `ALTER DATA_POLICY`, which has a grammar of its own.
    DataPolicy,
}

#[derive(Debug, Clone, Copy)]
enum NameFormat {
    /// `[<project_id>.]region-<location>.` and then these ids; an id without angle brackets
    /// is literal.
    InRegion {
        noun: &'static str,
        ids: &'static str,
    },
    Omitted,
    Unchecked,
}

use Support::{Supported, Unsupported, UnsupportedExploreDdl, UnsupportedOnceResolved};

/// An entity type all three statements support, with the most common restrictions.
const RESERVATION: Entity = Entity {
    sql: "RESERVATION",
    create: Supported(StatementType::CreateReservation),
    alter: Supported(StatementType::AlterReservation),
    drop: Supported(StatementType::DropReservation),
    allows_or_replace: false,
    allows_if_not_exists: true,
    alter_if_exists: IfExists::NotSupported,
    alter_actions: AlterActions::OnlySetOptions,
    name: NameFormat::InRegion {
        noun: "Reservation",
        ids: "<reservation_id>",
    },
    constant_options: Some((DdlVerb::Create, "Create Reservation")),
};

/// An entity that always exists, so that only `ALTER` supports it.
const PROJECT: Entity = Entity {
    sql: "PROJECT",
    create: Unsupported,
    alter: Supported(StatementType::AlterProject),
    drop: Unsupported,
    alter_if_exists: IfExists::DoesNotSupport,
    alter_actions: AlterActions::ExactlyOneSetOptions,
    name: NameFormat::Unchecked,
    constant_options: Some((DdlVerb::Alter, "project")),
    ..RESERVATION
};

static ENTITIES: [Entity; 9] = [
    Entity {
        sql: "ASSIGNMENT",
        create: Supported(StatementType::CreateAssignment),
        alter: UnsupportedOnceResolved,
        drop: Supported(StatementType::DropAssignment),
        allows_if_not_exists: false,
        name: NameFormat::InRegion {
            noun: "Assignment",
            ids: "<reservation_id>.<assignment_id>",
        },
        constant_options: None,
        ..RESERVATION
    },
    Entity {
        sql: "BI_CAPACITY",
        alter: Supported(StatementType::AlterBiCapacity),
        alter_actions: AlterActions::SetOptionsOrSetAs,
        name: NameFormat::InRegion {
            noun: "BI_CAPACITY",
            ids: BI_CAPACITY_ID,
        },
        constant_options: None,
        ..PROJECT
    },
    Entity {
        sql: "CAPACITY",
        create: Supported(StatementType::CreateCapacity),
        alter: Supported(StatementType::AlterCapacity),
        drop: Supported(StatementType::DropCapacity),
        allows_if_not_exists: false,
        name: NameFormat::InRegion {
            noun: "CapacityCommitment",
            ids: "<capacity_commitment_id>",
        },
        constant_options: None,
        ..RESERVATION
    },
    Entity {
        sql: "DATA_POLICY",
        create: Supported(StatementType::CreateDataPolicy),
        alter: Supported(StatementType::AlterDataPolicy),
        drop: Supported(StatementType::DropDataPolicy),
        allows_or_replace: true,
        alter_if_exists: IfExists::Allowed,
        alter_actions: AlterActions::DataPolicy,
        name: NameFormat::InRegion {
            noun: "Data policy",
            ids: "<data_policy_id>",
        },
        constant_options: None,
        ..RESERVATION
    },
    Entity {
        sql: "EXPLORE",
        create: UnsupportedExploreDdl,
        alter: Unsupported,
        drop: UnsupportedExploreDdl,
        alter_actions: AlterActions::OnlySetAs,
        name: NameFormat::Unchecked,
        constant_options: None,
        ..RESERVATION
    },
    Entity {
        sql: "ORGANIZATION",
        alter: Supported(StatementType::AlterOrganization),
        name: NameFormat::Omitted,
        constant_options: None,
        ..PROJECT
    },
    PROJECT,
    RESERVATION,
    Entity {
        sql: "RESERVATION_GROUP",
        create: Supported(StatementType::CreateReservationGroup),
        alter: Supported(StatementType::AlterReservationGroup),
        drop: Supported(StatementType::DropReservationGroup),
        name: NameFormat::InRegion {
            noun: "Reservation Group",
            ids: "<reservation_group_id>",
        },
        constant_options: None,
        ..RESERVATION
    },
];

/// The name of every entity type.
pub(crate) static ENTITY_TYPES: [&str; ENTITIES.len()] = {
    let mut names = [""; ENTITIES.len()];
    let mut index = 0;
    while index < names.len() {
        names[index] = ENTITIES[index].sql;
        index += 1;
    }
    names
};

const BI_CAPACITY_ID: &str = "default";
const INVALID_LOCATION: &str = "Location must be in the format: region-<region_name>.";
const INVALID_BI_CAPACITY_PATH: &str =
    "BI_CAPACITY path must be in the format: <project_id>.<location_id>.default";
const ORGANIZATION_WITH_A_PATH: &str = "It is illegal to specify an organization in the path expression of an ALTER ORGANIZATION \
     statement. ALTER ORGANIZATION statements can only be executed against the organization the \
     current project resides in. This is accomplished by omitting the path expression from the \
     ALTER ORGANIZATION statement.";

impl Entity {
    pub(crate) fn of(name: &str) -> Option<&'static Entity> {
        ENTITIES
            .iter()
            .find(|entity| name.eq_ignore_case(entity.sql))
    }

    const fn support(&self, verb: DdlVerb) -> Support {
        match verb {
            DdlVerb::Create => self.create,
            DdlVerb::Alter => self.alter,
            DdlVerb::Drop => self.drop,
        }
    }

    pub(crate) const fn statement_type(&self, verb: DdlVerb) -> Option<StatementType> {
        match self.support(verb) {
            Supported(statement_type) => Some(statement_type),
            Unsupported | UnsupportedOnceResolved | UnsupportedExploreDdl => None,
        }
    }

    pub(crate) fn check_statement(&self, verb: DdlVerb, span: Span) -> Result<()> {
        match self.support(verb) {
            Supported(_) | UnsupportedOnceResolved => Ok(()),
            Unsupported => Err(Error::bigquery_restriction(
                Some(span),
                self.unsupported_statement(verb),
            )),
            UnsupportedExploreDdl => Err(Error::bigquery_restriction(
                None,
                "EXPLORE DDL is not supported",
            )),
        }
    }

    pub(crate) fn error_once_resolved(&self, verb: DdlVerb) -> Option<String> {
        matches!(self.support(verb), UnsupportedOnceResolved)
            .then(|| self.unsupported_statement(verb))
    }

    fn unsupported_statement(&self, verb: DdlVerb) -> String {
        format!("{} {} is not supported", verb.sql(), self.sql)
    }

    /// Whether `CREATE` and `ALTER` have a grammar of their own, which takes no `TEMP`.
    pub(crate) fn has_own_grammar(&self) -> bool {
        self.alter_actions == AlterActions::DataPolicy
    }

    /// Whether `ALTER` must name the entity; the current project and organization go unnamed.
    pub(crate) fn alter_requires_name(&self) -> bool {
        self.alter_actions != AlterActions::ExactlyOneSetOptions
    }

    pub(crate) fn create_mode_error(&self, mode: CreateMode) -> Option<String> {
        let entity = self.sql;
        match mode {
            CreateMode::CreateOrReplace if !self.allows_or_replace => {
                Some(format!("CREATE OR REPLACE {entity} is not supported"))
            }
            CreateMode::CreateIfNotExists if !self.allows_if_not_exists => {
                Some(format!("CREATE {entity} IF NOT EXISTS is not supported"))
            }
            _ => None,
        }
    }

    pub(crate) fn alter_if_exists_error(&self) -> Option<String> {
        match self.alter_if_exists {
            IfExists::Allowed => None,
            IfExists::NotSupported => {
                Some(format!("ALTER {} IF EXISTS is not supported", self.sql))
            }
            IfExists::DoesNotSupport => {
                Some(format!("ALTER {} does not support IF EXISTS", self.sql))
            }
        }
    }

    pub(crate) fn name_error(&self, name_path: &[String]) -> Option<String> {
        let name_path = name_parts(name_path);
        let (noun, ids) = match self.name {
            NameFormat::InRegion { noun, ids } => (noun, ids),
            NameFormat::Omitted => {
                return (!name_path.is_empty()).then(|| ORGANIZATION_WITH_A_PATH.to_string());
            }
            NameFormat::Unchecked => return None,
        };
        let invalid_name =
            || format!("{noun} name must be in the format: [<project_id>.]region-<location>.{ids}");
        let Some(location) = name_path.len().checked_sub(ids.split('.').count() + 1) else {
            return Some(invalid_name());
        };
        if !name_path[location].starts_with("region-") {
            return Some(if location == 0 {
                invalid_name()
            } else {
                INVALID_LOCATION.to_string()
            });
        }
        (ids == BI_CAPACITY_ID && name_path.last() != Some(&BI_CAPACITY_ID))
            .then(|| INVALID_BI_CAPACITY_PATH.to_string())
    }
}
