use crate::ascii::EqIgnoreCase as _;
use crate::product::statement_type::StatementType;
use crate::product::{DdlVerb, VerbRejection, name_parts};
use std::borrow::Cow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Entity {
    Assignment,
    BiCapacity,
    Capacity,
    DataPolicy,
    Explore,
    Organization,
    Project,
    Reservation,
    ReservationGroup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Guard {
    Accepted,
    IsNotSupported,
    DoesNotSupport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AlterActions {
    OnlySetOptions,
    SetOptionsOrSetAs,
    ExactlyOneSetOptions,
    OnlySetAs,
    OwnGrammar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NameShape {
    Region {
        display: &'static str,
        shape: &'static str,
        trailing_ids: usize,
    },
    BiCapacity,
    ProjectId,
    OmittedEntirely,
    Unmodelled,
}

const RESERVATION_SHAPE: &str = "[<project_id>.]region-<location>.<reservation_id>";
const CAPACITY_SHAPE: &str = "[<project_id>.]region-<location>.<capacity_commitment_id>";
const ASSIGNMENT_SHAPE: &str = "[<project_id>.]region-<location>.<reservation_id>.<assignment_id>";
const RESERVATION_GROUP_SHAPE: &str = "[<project_id>.]region-<location>.<reservation_group_id>";
const DATA_POLICY_SHAPE: &str = "[<project_id>.]region-<location>.<data_policy_id>";
const BI_CAPACITY_SHAPE: &str = "[<project_id>.]region-<location>.default";

const LOCATION_MUST_BE_A_REGION: &str = "Location must be in the format: region-<region_name>.";
const BI_CAPACITY_PATH_SHAPE: &str =
    "BI_CAPACITY path must be in the format: <project_id>.<location_id>.default";
const EXPLORE_DDL_IS_NOT_SUPPORTED: &str = "EXPLORE DDL is not supported";
const ORGANIZATION_TAKES_NO_PATH: &str = "It is illegal to specify an organization in the path expression of an ALTER ORGANIZATION \
     statement. ALTER ORGANIZATION statements can only be executed against the organization the \
     current project resides in. This is accomplished by omitting the path expression from the \
     ALTER ORGANIZATION statement.";

const REGION_PREFIX: &str = "region-";
const BI_CAPACITY_ID: &str = "default";

impl Entity {
    pub(crate) const ALL: &'static [Entity] = &[
        Entity::Assignment,
        Entity::BiCapacity,
        Entity::Capacity,
        Entity::DataPolicy,
        Entity::Explore,
        Entity::Organization,
        Entity::Project,
        Entity::Reservation,
        Entity::ReservationGroup,
    ];

    pub(crate) const WRITTEN: [&'static str; Entity::ALL.len()] = {
        let mut written = [""; Entity::ALL.len()];
        let mut index = 0;
        while index < written.len() {
            written[index] = Entity::ALL[index].written();
            index += 1;
        }
        written
    };

    pub(crate) fn of(written: &str) -> Option<Entity> {
        Entity::ALL
            .iter()
            .copied()
            .find(|entity| written.eq_ignore_case(entity.written()))
    }

    pub(crate) const fn written(self) -> &'static str {
        match self {
            Entity::Assignment => "ASSIGNMENT",
            Entity::BiCapacity => "BI_CAPACITY",
            Entity::Capacity => "CAPACITY",
            Entity::DataPolicy => "DATA_POLICY",
            Entity::Explore => "EXPLORE",
            Entity::Organization => "ORGANIZATION",
            Entity::Project => "PROJECT",
            Entity::Reservation => "RESERVATION",
            Entity::ReservationGroup => "RESERVATION_GROUP",
        }
    }

    pub(crate) const fn statement_type(self, verb: DdlVerb) -> Option<StatementType> {
        match (self, verb) {
            (Entity::Assignment, DdlVerb::Create) => Some(StatementType::CreateAssignment),
            (Entity::Assignment, DdlVerb::Drop) => Some(StatementType::DropAssignment),
            (Entity::BiCapacity, DdlVerb::Alter) => Some(StatementType::AlterBiCapacity),
            (Entity::Capacity, DdlVerb::Create) => Some(StatementType::CreateCapacity),
            (Entity::Capacity, DdlVerb::Alter) => Some(StatementType::AlterCapacity),
            (Entity::Capacity, DdlVerb::Drop) => Some(StatementType::DropCapacity),
            (Entity::DataPolicy, DdlVerb::Create) => Some(StatementType::CreateDataPolicy),
            (Entity::DataPolicy, DdlVerb::Alter) => Some(StatementType::AlterDataPolicy),
            (Entity::DataPolicy, DdlVerb::Drop) => Some(StatementType::DropDataPolicy),
            (Entity::Organization, DdlVerb::Alter) => Some(StatementType::AlterOrganization),
            (Entity::Project, DdlVerb::Alter) => Some(StatementType::AlterProject),
            (Entity::Reservation, DdlVerb::Create) => Some(StatementType::CreateReservation),
            (Entity::Reservation, DdlVerb::Alter) => Some(StatementType::AlterReservation),
            (Entity::Reservation, DdlVerb::Drop) => Some(StatementType::DropReservation),
            (Entity::ReservationGroup, DdlVerb::Create) => {
                Some(StatementType::CreateReservationGroup)
            }
            (Entity::ReservationGroup, DdlVerb::Alter) => {
                Some(StatementType::AlterReservationGroup)
            }
            (Entity::ReservationGroup, DdlVerb::Drop) => Some(StatementType::DropReservationGroup),
            (Entity::Assignment, DdlVerb::Alter)
            | (
                Entity::BiCapacity | Entity::Organization | Entity::Project,
                DdlVerb::Create | DdlVerb::Drop,
            )
            | (Entity::Explore, _) => None,
        }
    }

    pub(crate) const fn feature_rejection(self, verb: DdlVerb) -> Option<&'static str> {
        match (self, verb) {
            (Entity::Explore, DdlVerb::Create | DdlVerb::Drop) => {
                Some(EXPLORE_DDL_IS_NOT_SUPPORTED)
            }
            (Entity::Explore, DdlVerb::Alter)
            | (
                Entity::Assignment
                | Entity::BiCapacity
                | Entity::Capacity
                | Entity::DataPolicy
                | Entity::Organization
                | Entity::Project
                | Entity::Reservation
                | Entity::ReservationGroup,
                _,
            ) => None,
        }
    }

    pub(crate) fn verb_rejection(self, verb: DdlVerb) -> Option<VerbRejection> {
        let rejection: fn(Cow<'static, str>) -> VerbRejection = match (self, verb) {
            (Entity::Assignment, DdlVerb::Alter) => VerbRejection::Unpositioned,
            (Entity::Explore, DdlVerb::Alter)
            | (
                Entity::BiCapacity | Entity::Organization | Entity::Project,
                DdlVerb::Create | DdlVerb::Drop,
            ) => VerbRejection::Positioned,
            _ => return None,
        };
        Some(rejection(Cow::Owned(format!(
            "{} {} is not supported",
            verb.written(),
            self.written()
        ))))
    }

    pub(crate) const fn option_evaluation_noun(self, verb: DdlVerb) -> Option<&'static str> {
        match (self, verb) {
            (Entity::Project, DdlVerb::Alter) => Some("project"),
            (Entity::Reservation, DdlVerb::Create) => Some("Create Reservation"),
            (Entity::Project, DdlVerb::Create | DdlVerb::Drop)
            | (Entity::Reservation, DdlVerb::Alter | DdlVerb::Drop)
            | (
                Entity::Assignment
                | Entity::BiCapacity
                | Entity::Capacity
                | Entity::DataPolicy
                | Entity::Explore
                | Entity::Organization
                | Entity::ReservationGroup,
                _,
            ) => None,
        }
    }

    const fn create_if_not_exists(self) -> Guard {
        match self {
            Entity::DataPolicy
            | Entity::Reservation
            | Entity::ReservationGroup
            | Entity::BiCapacity
            | Entity::Explore
            | Entity::Organization
            | Entity::Project => Guard::Accepted,
            Entity::Assignment | Entity::Capacity => Guard::IsNotSupported,
        }
    }

    const fn create_or_replace(self) -> Guard {
        match self {
            Entity::DataPolicy
            | Entity::BiCapacity
            | Entity::Explore
            | Entity::Organization
            | Entity::Project => Guard::Accepted,
            Entity::Assignment
            | Entity::Capacity
            | Entity::Reservation
            | Entity::ReservationGroup => Guard::IsNotSupported,
        }
    }

    const fn alter_if_exists(self) -> Guard {
        match self {
            Entity::DataPolicy | Entity::Explore => Guard::Accepted,
            Entity::Assignment
            | Entity::Capacity
            | Entity::Reservation
            | Entity::ReservationGroup => Guard::IsNotSupported,
            Entity::BiCapacity | Entity::Organization | Entity::Project => Guard::DoesNotSupport,
        }
    }

    pub(crate) const fn alter_actions(self) -> AlterActions {
        match self {
            Entity::Assignment
            | Entity::Capacity
            | Entity::Reservation
            | Entity::ReservationGroup => AlterActions::OnlySetOptions,
            Entity::BiCapacity => AlterActions::SetOptionsOrSetAs,
            Entity::Organization | Entity::Project => AlterActions::ExactlyOneSetOptions,
            Entity::Explore => AlterActions::OnlySetAs,
            Entity::DataPolicy => AlterActions::OwnGrammar,
        }
    }

    pub(crate) const fn create_parses_a_scope(self) -> bool {
        match self {
            Entity::DataPolicy => false,
            Entity::Assignment
            | Entity::BiCapacity
            | Entity::Capacity
            | Entity::Explore
            | Entity::Organization
            | Entity::Project
            | Entity::Reservation
            | Entity::ReservationGroup => true,
        }
    }

    pub(crate) const fn alter_requires_a_path(self) -> bool {
        !matches!(self, Entity::Organization | Entity::Project)
    }

    const fn name_shape(self) -> NameShape {
        match self {
            Entity::Assignment => NameShape::Region {
                display: "Assignment",
                shape: ASSIGNMENT_SHAPE,
                trailing_ids: 2,
            },
            Entity::Capacity => NameShape::Region {
                display: "CapacityCommitment",
                shape: CAPACITY_SHAPE,
                trailing_ids: 1,
            },
            Entity::DataPolicy => NameShape::Region {
                display: "Data policy",
                shape: DATA_POLICY_SHAPE,
                trailing_ids: 1,
            },
            Entity::Reservation => NameShape::Region {
                display: "Reservation",
                shape: RESERVATION_SHAPE,
                trailing_ids: 1,
            },
            Entity::ReservationGroup => NameShape::Region {
                display: "Reservation Group",
                shape: RESERVATION_GROUP_SHAPE,
                trailing_ids: 1,
            },
            Entity::BiCapacity => NameShape::BiCapacity,
            Entity::Project => NameShape::ProjectId,
            Entity::Organization => NameShape::OmittedEntirely,
            Entity::Explore => NameShape::Unmodelled,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Modifier {
    CreateOrReplace,
    CreateIfNotExists,
    AlterIfExists,
}

impl Modifier {
    fn statement(self, entity: Entity) -> String {
        let entity = entity.written();
        match self {
            Modifier::CreateOrReplace => format!("CREATE OR REPLACE {entity}"),
            Modifier::CreateIfNotExists => format!("CREATE {entity} IF NOT EXISTS"),
            Modifier::AlterIfExists => format!("ALTER {entity} IF EXISTS"),
        }
    }

    const fn spelling(self) -> &'static str {
        match self {
            Modifier::CreateOrReplace => "OR REPLACE",
            Modifier::CreateIfNotExists => "IF NOT EXISTS",
            Modifier::AlterIfExists => "IF EXISTS",
        }
    }

    const fn verb(self) -> DdlVerb {
        match self {
            Modifier::CreateOrReplace | Modifier::CreateIfNotExists => DdlVerb::Create,
            Modifier::AlterIfExists => DdlVerb::Alter,
        }
    }
}

pub(crate) fn name_rejection(entity: Entity, name_path: &[String]) -> Option<String> {
    let name_path = name_parts(name_path);
    let (display, shape, trailing_ids) = match entity.name_shape() {
        NameShape::Region {
            display,
            shape,
            trailing_ids,
        } => (display, shape, trailing_ids),
        NameShape::BiCapacity => (entity.written(), BI_CAPACITY_SHAPE, 1),
        NameShape::OmittedEntirely => {
            return (!name_path.is_empty()).then(|| ORGANIZATION_TAKES_NO_PATH.to_string());
        }
        NameShape::ProjectId | NameShape::Unmodelled => return None,
    };
    let wants_the_whole_shape = || format!("{display} name must be in the format: {shape}");
    let Some(location) = name_path.len().checked_sub(trailing_ids + 1) else {
        return Some(wants_the_whole_shape());
    };
    if !name_path[location].starts_with(REGION_PREFIX) {
        return Some(if location == 0 {
            wants_the_whole_shape()
        } else {
            LOCATION_MUST_BE_A_REGION.to_string()
        });
    }
    if entity == Entity::BiCapacity && name_path[name_path.len() - 1] != BI_CAPACITY_ID {
        return Some(BI_CAPACITY_PATH_SHAPE.to_string());
    }
    None
}

pub(crate) fn modifier_rejection(entity: Entity, modifier: Modifier) -> Option<String> {
    let guard = match modifier {
        Modifier::CreateOrReplace => entity.create_or_replace(),
        Modifier::CreateIfNotExists => entity.create_if_not_exists(),
        Modifier::AlterIfExists => entity.alter_if_exists(),
    };
    match guard {
        Guard::Accepted => None,
        Guard::IsNotSupported => Some(format!("{} is not supported", modifier.statement(entity))),
        Guard::DoesNotSupport => Some(format!(
            "{} {} does not support {}",
            modifier.verb().written(),
            entity.written(),
            modifier.spelling()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_verb_publishes_a_statement_type_exactly_when_nothing_rejects_it() {
        for entity in Entity::ALL {
            for verb in [DdlVerb::Create, DdlVerb::Alter, DdlVerb::Drop] {
                let rejected = entity.verb_rejection(verb).is_some()
                    || entity.feature_rejection(verb).is_some();
                assert_eq!(
                    entity.statement_type(verb).is_none(),
                    rejected,
                    "{} {} disagrees about whether it is offered",
                    verb.written(),
                    entity.written()
                );
            }
        }
    }

    #[test]
    fn the_entity_type_is_read_case_insensitively() {
        assert_eq!(Entity::of("reSERVAtion"), Some(Entity::Reservation));
        assert_eq!(
            Entity::of("reservation_group"),
            Some(Entity::ReservationGroup)
        );
        assert_eq!(Entity::of("semantic_model"), None);
    }

    #[test]
    fn a_name_wants_its_own_shape_when_it_holds_no_location_at_all() {
        let bare = [String::from("admin_res_bare")];
        assert_eq!(
            name_rejection(Entity::Reservation, &bare).as_deref(),
            Some(
                "Reservation name must be in the format: [<project_id>.]region-<location>.<reservation_id>"
            )
        );
        assert_eq!(
            name_rejection(Entity::Capacity, &bare).as_deref(),
            Some(
                "CapacityCommitment name must be in the format: [<project_id>.]region-<location>.<capacity_commitment_id>"
            )
        );
        assert_eq!(
            name_rejection(Entity::ReservationGroup, &bare).as_deref(),
            Some(
                "Reservation Group name must be in the format: [<project_id>.]region-<location>.<reservation_group_id>"
            )
        );
        assert_eq!(
            name_rejection(Entity::DataPolicy, &bare).as_deref(),
            Some(
                "Data policy name must be in the format: [<project_id>.]region-<location>.<data_policy_id>"
            )
        );
        assert_eq!(
            name_rejection(Entity::BiCapacity, &bare).as_deref(),
            Some(
                "BI_CAPACITY name must be in the format: [<project_id>.]region-<location>.default"
            )
        );
        assert_eq!(
            name_rejection(Entity::Assignment, &bare).as_deref(),
            Some(
                "Assignment name must be in the format: [<project_id>.]region-<location>.<reservation_id>.<assignment_id>"
            )
        );
    }

    fn path(written: &str) -> Vec<String> {
        written.split('.').map(str::to_string).collect()
    }

    #[test]
    fn the_location_is_read_from_the_end_and_the_project_may_be_several_parts() {
        assert_eq!(
            name_rejection(Entity::Reservation, &path("region-us.r")),
            None
        );
        assert_eq!(
            name_rejection(Entity::Reservation, &path("p.region-us.r")),
            None
        );
        assert_eq!(
            name_rejection(Entity::Reservation, &path("a.b.region-us.r")),
            None
        );
        assert_eq!(
            name_rejection(Entity::Reservation, &path("p.us.r")).as_deref(),
            Some(LOCATION_MUST_BE_A_REGION)
        );
        assert_eq!(
            name_rejection(Entity::Assignment, &path("region-us.r.a")),
            None
        );
        assert_eq!(
            name_rejection(Entity::Assignment, &path("p.region-us.r.a")),
            None
        );
        assert_eq!(
            name_rejection(Entity::Assignment, &path("p.region-us.r.a.more")).as_deref(),
            Some(LOCATION_MUST_BE_A_REGION)
        );
        assert_eq!(
            name_rejection(Entity::Assignment, &path("p.region-us.a")).as_deref(),
            Some(
                "Assignment name must be in the format: [<project_id>.]region-<location>.<reservation_id>.<assignment_id>"
            )
        );
    }

    #[test]
    fn bi_capacity_is_a_singleton_whose_id_must_be_default() {
        assert_eq!(
            name_rejection(Entity::BiCapacity, &path("region-us.default")),
            None
        );
        assert_eq!(
            name_rejection(Entity::BiCapacity, &path("p.region-us.default")),
            None
        );
        assert_eq!(
            name_rejection(Entity::BiCapacity, &path("p.region-us.notdefault")).as_deref(),
            Some(BI_CAPACITY_PATH_SHAPE)
        );
    }

    #[test]
    fn the_region_prefix_and_the_bi_capacity_id_are_compared_case_sensitively() {
        assert_eq!(
            name_rejection(Entity::Reservation, &path("p.REGION-US.r")).as_deref(),
            Some(LOCATION_MUST_BE_A_REGION)
        );
        assert_eq!(
            name_rejection(Entity::Reservation, &path("p.Region-Us.r")).as_deref(),
            Some(LOCATION_MUST_BE_A_REGION)
        );
        assert_eq!(
            name_rejection(Entity::BiCapacity, &path("p.region-us.DEFAULT")).as_deref(),
            Some(BI_CAPACITY_PATH_SHAPE)
        );
    }

    #[test]
    fn an_organization_names_nothing() {
        assert_eq!(name_rejection(Entity::Organization, &[]), None);
        assert_eq!(
            name_rejection(Entity::Organization, &path("p.region-us.o")).as_deref(),
            Some(ORGANIZATION_TAKES_NO_PATH)
        );
    }
}
