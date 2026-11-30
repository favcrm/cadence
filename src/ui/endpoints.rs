//! The board's endpoint table (CAD-1664; slices CAD-1670, CAD-1682).
//!
//! One row declares a route's method, path, admission class and the parameters
//! it binds, so the dispatcher and [`super::operator::route_class`] cannot
//! disagree. A group moves whole — never half a stem — so no path is ever owned
//! by two mechanisms.
//!
//! A write row without its arm does not compile: `write_route` matches on
//! [`RouteId`] with no catch-all. `read_dispatch` also matches on it, but keeps
//! a catch-all that refuses a write row with `500`, so a *read* row without its
//! arm answers `500` at runtime instead of failing the build — its test has to
//! catch that.

use super::operator::RouteClass;
use super::serve::err_response;
use super::write_path::HttpResp;

/// Parameters a row can bind. Two is every parameterised route today
/// (`{id}` and `{tag}`); a row needing more extends this and its array.
const MAX_PARAMS: usize = 2;

/// One route the table owns. One variant per dispatch arm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RouteId {
    // CAD-1670: the session paths.
    SessionOpen,
    SessionLogout,
    SessionDeviceCode,
    SessionDevicePoll,
    // CAD-1682: the app-installations write stem and the explorer's exact paths.
    WorkspaceInstall,
    WorkspaceCheck,
    WorkspaceUpload,
    WorkspaceUploadCheck,
    WorkspaceMigrate,
    CatalogRecover,
    WorkspaceRecover,
    WorkspaceUpgrade,
    WorkspaceUpgradeCheck,
    WorkspaceUpgradeRecover,
    Conversations,
    WorkspaceList,
    WorkspaceShow,
    ConversationsRead,
    AgentDetail,
    AgentRoles,
    ExplorerUpdateCheck,
    AutomaticUpdatesGet,
    AutomaticUpdatesSet,
    ExplorerRemovePreview,
    ExplorerRemove,
    ExplorerRestore,
    MemberAccessGet,
    MemberAccessGrant,
    MemberAccessRevoke,
    Mount,
    UpdateStart,
    UpdateCheck,
    SettingsAgents,
    SettingsAgentsCatalog,
    SettingsAgentsSync,
    SettingsAgentsPreview,
    ModelDefaults,
    Locale,
    TimeZone,
    Reports,
    AgentRegister,
    AgentProfileCreate,
    CatalogInstall,
    CatalogGitCheck,
    CatalogRequest,
    FavoriteSet,
    FavoriteDefault,
    FavoriteOpened,
    RequestDismiss,
    ArtifactRead,
    ArtifactVersions,
    ProjectCreate,
    ProjectPolicy,
    ProjectLifecycle,
    ProjectArchive,
    ProjectRestore,
    ProjectPatch,
    MilestoneCreate,
    IssueDeliverableSubmit,
    IssueDeliverableDecide,
    ProjectFinancialsGet,
    ProjectBudgetUpsert,
    ProjectVariationPropose,
    ProjectVariationApprove,
    ProjectQuotationDraft,
    ProjectVendorQuoteAward,
    ProjectClientQuoteAdvance,
    ProjectBillSubmit,
    ProjectClientInvoiceDraft,
    ProjectVendorBillApprove,
    ProjectVendorAssign,
    ProjectShareLinkCreate,
    ProjectShareLinkRevoke,
}

/// How one bound parameter is validated, and what a failure answers.
///
/// `invalid` is the pair the arm answered before the migration: the mount and
/// recovery families fell through to `404 no such write route`, while an empty
/// explorer id returned `400 missing installation id` from its handler.
pub(super) struct Binding {
    pub name: &'static str,
    /// Whether an empty segment binds at all. The explorer id must bind it so
    /// its validator can answer the 400; every other row rejects it as a miss.
    pub allow_empty: bool,
    pub validate: fn(&str) -> bool,
    pub invalid: (u16, &'static str),
}

/// One row: the method it answers, the path it owns, its class, its parameters.
pub(super) struct Endpoint {
    pub id: RouteId,
    pub method: &'static str,
    pub pattern: &'static str,
    pub class: RouteClass,
    pub bindings: &'static [Binding],
}

fn non_empty(value: &str) -> bool {
    !value.is_empty()
}

/// The mount route's installation id, as `mount_route` enforced it before
/// the table owned the path (CAD-1682).
fn valid_install_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// The mount route's screen tag (`app_screen_pkg::valid_tag`).
fn valid_tag(value: &str) -> bool {
    crate::issue::app_screen_pkg::valid_tag(value)
}

const INSTALL_ID: &[Binding] = &[Binding {
    name: "id",
    allow_empty: false,
    validate: non_empty,
    invalid: (404, "no such write route"),
}];

/// The explorer's id: it binds an empty segment so the row can answer the
/// handler's `400 missing installation id`, exactly as before.
const EXPLORER_ID: &[Binding] = &[Binding {
    name: "id",
    allow_empty: true,
    validate: non_empty,
    invalid: (400, "missing installation id"),
}];

/// The show row's id keeps the arm's own predicate: a non-empty segment
/// without a slash (an empty id 404s in the chain today).
const SHOW_ID: &[Binding] = &[Binding {
    name: "id",
    allow_empty: false,
    validate: non_empty,
    invalid: (404, "not found"),
}];

/// The agent-detail alias: the arm's own grammar, with its own 400.
const ALIAS_BINDING: &[Binding] = &[Binding {
    name: "alias",
    allow_empty: true,
    validate: valid_alias,
    invalid: (400, "bad agent alias"),
}];

/// `[A-Za-z0-9._-]{1,80}`, as the read arm enforced before the table.
fn valid_alias(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// The project key on a policy write: the same grammar the tracker's own
/// `check_key` enforces, answered as the read arms answer it.
const PROJECT_KEY: &[Binding] = &[Binding {
    name: "key",
    allow_empty: false,
    validate: crate::issue::model::valid_key,
    invalid: (400, "bad project key"),
}];

const ISSUE_ID: &[Binding] = &[Binding {
    name: "issue",
    allow_empty: false,
    validate: crate::issue::model::valid_id,
    invalid: (400, "bad issue id"),
}];

const PROJECT_KEY_ITEM: &[Binding] = &[
    Binding {
        name: "key",
        allow_empty: false,
        validate: crate::issue::model::valid_key,
        invalid: (400, "bad project key"),
    },
    Binding {
        name: "item",
        allow_empty: false,
        validate: valid_alias,
        invalid: (400, "bad item id"),
    },
];

const MOUNT_BINDINGS: &[Binding] = &[
    Binding {
        name: "id",
        allow_empty: false,
        validate: valid_install_id,
        invalid: (404, "no such write route"),
    },
    Binding {
        name: "tag",
        allow_empty: false,
        validate: valid_tag,
        invalid: (404, "no such write route"),
    },
];

/// CAD-1726: an artifact id is the daemon-minted `art-…` grammar; the
/// version is a positive integer. Anything else is a miss.
fn valid_artifact_id(value: &str) -> bool {
    crate::store::artifact_id(value)
}

fn valid_version(value: &str) -> bool {
    value.len() <= 9 && value.parse::<u32>().is_ok_and(|v| v >= 1)
}

const ARTIFACT_ID: &[Binding] = &[Binding {
    name: "artifact",
    allow_empty: false,
    validate: valid_artifact_id,
    invalid: (404, "no such artifact"),
}];

const ARTIFACT_VERSION: &[Binding] = &[
    Binding {
        name: "artifact",
        allow_empty: false,
        validate: valid_artifact_id,
        invalid: (404, "no such artifact"),
    },
    Binding {
        name: "version",
        allow_empty: false,
        validate: valid_version,
        invalid: (404, "no such artifact"),
    },
];

macro_rules! row {
    ($id:ident, $pattern:literal, $class:ident, $bindings:expr) => {
        Endpoint {
            id: RouteId::$id,
            method: "POST",
            pattern: $pattern,
            class: RouteClass::$class,
            bindings: $bindings,
        }
    };
}

macro_rules! patch {
    ($id:ident, $pattern:literal, $class:ident, $bindings:expr) => {
        Endpoint {
            id: RouteId::$id,
            method: "PATCH",
            pattern: $pattern,
            class: RouteClass::$class,
            bindings: $bindings,
        }
    };
}

macro_rules! get {
    ($id:ident, $pattern:literal, $class:ident, $bindings:expr) => {
        Endpoint {
            id: RouteId::$id,
            method: "GET",
            pattern: $pattern,
            class: RouteClass::$class,
            bindings: $bindings,
        }
    };
}

/// Every route this table owns, in match order.
///
/// Order matters for exactly one pair: `/migrations/{id}/recover` must precede
/// `/{id}/upgrade/recover`, because `POST
/// /api/app-installations/migrations/upgrade/recover` satisfies both and the
/// pre-migration chain relayed catalog recovery with id `upgrade`.
pub(super) const ENDPOINTS: &[Endpoint] = &[
    row!(SessionOpen, "/api/session", Session, &[]),
    row!(SessionLogout, "/api/session/logout", Session, &[]),
    row!(SessionDeviceCode, "/api/session/device/code", Session, &[]),
    row!(SessionDevicePoll, "/api/session/device/poll", Session, &[]),
    row!(
        WorkspaceInstall,
        "/api/app-installations",
        OperatorOnly,
        &[]
    ),
    row!(
        WorkspaceCheck,
        "/api/app-installations/check",
        OperatorOnly,
        &[]
    ),
    row!(
        WorkspaceUpload,
        "/api/app-installations/upload",
        OperatorOnly,
        &[]
    ),
    row!(
        WorkspaceUploadCheck,
        "/api/app-installations/upload/check",
        OperatorOnly,
        &[]
    ),
    row!(
        WorkspaceMigrate,
        "/api/app-installations/migrate",
        OperatorOnly,
        &[]
    ),
    row!(
        CatalogRecover,
        "/api/app-installations/migrations/{id}/recover",
        OperatorOnly,
        INSTALL_ID
    ),
    row!(
        WorkspaceRecover,
        "/api/app-installations/{id}/recover",
        OperatorOnly,
        INSTALL_ID
    ),
    row!(
        WorkspaceUpgrade,
        "/api/app-installations/{id}/upgrade",
        OperatorOnly,
        INSTALL_ID
    ),
    row!(
        WorkspaceUpgradeCheck,
        "/api/app-installations/{id}/upgrade/check",
        OperatorOnly,
        INSTALL_ID
    ),
    row!(
        WorkspaceUpgradeRecover,
        "/api/app-installations/{id}/upgrade/recover",
        OperatorOnly,
        INSTALL_ID
    ),
    row!(
        Conversations,
        "/api/app-installations/{id}/conversations",
        OperatorOnly,
        INSTALL_ID
    ),
    get!(WorkspaceList, "/api/app-installations", OperatorOnly, &[]),
    get!(
        WorkspaceShow,
        "/api/app-installations/{id}",
        ScreenRead,
        SHOW_ID
    ),
    get!(
        ConversationsRead,
        "/api/app-installations/{id}/conversations",
        OperatorOnly,
        INSTALL_ID
    ),
    get!(
        AgentDetail,
        "/api/agents/{alias}",
        CallerScoped,
        ALIAS_BINDING
    ),
    // CAD-1752: the role catalogue is a read for any signed-in viewer.
    get!(AgentRoles, "/api/agent-roles", AgentAllowed, &[]),
    row!(
        ExplorerUpdateCheck,
        "/api/app-installations/{id}/update-check",
        OperatorOnly,
        EXPLORER_ID
    ),
    get!(
        AutomaticUpdatesGet,
        "/api/app-installations/{id}/automatic-updates",
        OperatorOnly,
        EXPLORER_ID
    ),
    row!(
        AutomaticUpdatesSet,
        "/api/app-installations/{id}/automatic-updates",
        OperatorOnly,
        EXPLORER_ID
    ),
    row!(
        ExplorerRemovePreview,
        "/api/app-installations/{id}/remove-preview",
        OperatorOnly,
        EXPLORER_ID
    ),
    row!(
        ExplorerRemove,
        "/api/app-installations/{id}/remove",
        OperatorOnly,
        EXPLORER_ID
    ),
    row!(
        ExplorerRestore,
        "/api/app-installations/{id}/restore",
        OperatorOnly,
        EXPLORER_ID
    ),
    // CAD-2215: member access is the operator's decision, read and written on
    // one exact installation. The path's id is the only install the route
    // names; the live roster proof rides the board's verified public session.
    get!(
        MemberAccessGet,
        "/api/app-installations/{id}/member-access",
        OperatorOnly,
        EXPLORER_ID
    ),
    row!(
        MemberAccessGrant,
        "/api/app-installations/{id}/member-access",
        OperatorOnly,
        EXPLORER_ID
    ),
    row!(
        MemberAccessRevoke,
        "/api/app-installations/{id}/member-access/revoke",
        OperatorOnly,
        EXPLORER_ID
    ),
    row!(
        Mount,
        "/api/app-installations/{id}/screens/{tag}/mount",
        ScreenRead,
        MOUNT_BINDINGS
    ),
    get!(
        ArtifactRead,
        "/api/artifacts/{artifact}/{version}",
        OperatorOnly,
        ARTIFACT_VERSION
    ),
    get!(
        ArtifactVersions,
        "/api/artifacts/{artifact}",
        OperatorOnly,
        ARTIFACT_ID
    ),
    row!(UpdateStart, "/api/update", OperatorOnly, &[]),
    row!(UpdateCheck, "/api/update/check", OperatorOnly, &[]),
    row!(SettingsAgents, "/api/settings/agents", OperatorOnly, &[]),
    row!(
        SettingsAgentsCatalog,
        "/api/settings/agents/catalog",
        OperatorOnly,
        &[]
    ),
    row!(
        SettingsAgentsSync,
        "/api/settings/agents/sync",
        OperatorOnly,
        &[]
    ),
    row!(
        SettingsAgentsPreview,
        "/api/settings/agents/preview",
        OperatorOnly,
        &[]
    ),
    row!(
        ModelDefaults,
        "/api/settings/model-defaults",
        OperatorOnly,
        &[]
    ),
    row!(Locale, "/api/locale", CallerScoped, &[]),
    row!(TimeZone, "/api/time-zone", CallerScoped, &[]),
    row!(ProjectCreate, "/api/projects", OperatorOnly, &[]),
    row!(
        ProjectPolicy,
        "/api/projects/{key}/policy",
        OperatorOnly,
        PROJECT_KEY
    ),
    get!(
        ProjectLifecycle,
        "/api/projects/{key}/lifecycle",
        OperatorOnly,
        PROJECT_KEY
    ),
    row!(
        ProjectArchive,
        "/api/projects/{key}/archive",
        OperatorOnly,
        PROJECT_KEY
    ),
    row!(
        ProjectRestore,
        "/api/projects/{key}/restore",
        OperatorOnly,
        PROJECT_KEY
    ),
    patch!(
        ProjectPatch,
        "/api/projects/{key}",
        OperatorOnly,
        PROJECT_KEY
    ),
    row!(
        MilestoneCreate,
        "/api/projects/{key}/milestones",
        OperatorOnly,
        PROJECT_KEY
    ),
    row!(
        IssueDeliverableSubmit,
        "/api/issues/{issue}/deliverable/submit",
        AgentAllowed,
        ISSUE_ID
    ),
    row!(
        IssueDeliverableDecide,
        "/api/issues/{issue}/deliverable/decide",
        OperatorOnly,
        ISSUE_ID
    ),
    get!(
        ProjectFinancialsGet,
        "/api/projects/{key}/financials",
        CallerScoped,
        PROJECT_KEY
    ),
    row!(
        ProjectBudgetUpsert,
        "/api/projects/{key}/financials/budget",
        OperatorOnly,
        PROJECT_KEY
    ),
    row!(
        ProjectVariationPropose,
        "/api/projects/{key}/financials/variations",
        AgentAllowed,
        PROJECT_KEY
    ),
    row!(
        ProjectVariationApprove,
        "/api/projects/{key}/financials/variations/{item}/approve",
        OperatorOnly,
        PROJECT_KEY_ITEM
    ),
    row!(
        ProjectQuotationDraft,
        "/api/projects/{key}/financials/quotations",
        AgentAllowed,
        PROJECT_KEY
    ),
    row!(
        ProjectVendorQuoteAward,
        "/api/projects/{key}/financials/quotations/{item}/award",
        OperatorOnly,
        PROJECT_KEY_ITEM
    ),
    row!(
        ProjectClientQuoteAdvance,
        "/api/projects/{key}/financials/quotations/{item}/advance",
        OperatorOnly,
        PROJECT_KEY_ITEM
    ),
    row!(
        ProjectBillSubmit,
        "/api/projects/{key}/financials/invoices",
        AgentAllowed,
        PROJECT_KEY
    ),
    row!(
        ProjectClientInvoiceDraft,
        "/api/projects/{key}/financials/invoices/{item}/draft",
        OperatorOnly,
        PROJECT_KEY_ITEM
    ),
    row!(
        ProjectVendorBillApprove,
        "/api/projects/{key}/financials/bills/{item}/approve",
        OperatorOnly,
        PROJECT_KEY_ITEM
    ),
    row!(
        ProjectVendorAssign,
        "/api/projects/{key}/financials/vendors",
        OperatorOnly,
        PROJECT_KEY
    ),
    row!(
        ProjectShareLinkCreate,
        "/api/projects/{key}/share-links",
        OperatorOnly,
        PROJECT_KEY
    ),
    row!(
        ProjectShareLinkRevoke,
        "/api/projects/{key}/share-links/{item}/revoke",
        OperatorOnly,
        PROJECT_KEY_ITEM
    ),
    row!(Reports, "/api/reports", AgentAllowed, &[]),
    row!(AgentRegister, "/api/agents", OperatorOnly, &[]),
    row!(AgentProfileCreate, "/api/agent-profiles", OperatorOnly, &[]),
    row!(
        CatalogInstall,
        "/api/app-catalog/install",
        OperatorOnly,
        &[]
    ),
    row!(
        CatalogGitCheck,
        "/api/app-catalog/git-check",
        OperatorOnly,
        &[]
    ),
    row!(
        CatalogRequest,
        "/api/app-catalog/request",
        AgentAllowed,
        &[]
    ),
    row!(FavoriteSet, "/api/app-favorites", AgentAllowed, &[]),
    row!(
        FavoriteDefault,
        "/api/app-favorites/default",
        OperatorOnly,
        &[]
    ),
    row!(
        FavoriteOpened,
        "/api/app-favorites/opened",
        AgentAllowed,
        &[]
    ),
    row!(
        RequestDismiss,
        "/api/app-requests/dismiss",
        OperatorOnly,
        &[]
    ),
];

impl Endpoint {
    fn binding(&self, name: &str) -> Option<&'static Binding> {
        self.bindings.iter().find(|binding| binding.name == name)
    }
}

/// A row plus the parameters it bound from one path.
pub(super) struct Bound<'p> {
    pub endpoint: &'static Endpoint,
    params: [Option<(&'static str, &'p str)>; MAX_PARAMS],
}

impl<'p> Bound<'p> {
    pub fn get(&self, name: &str) -> Option<&'p str> {
        self.params
            .iter()
            .flatten()
            .find(|(bound, _)| *bound == name)
            .map(|(_, value)| *value)
    }

    /// The row's refusal when a bound value fails its validator, or `None`.
    pub fn invalid(&self) -> Option<HttpResp> {
        for (name, value) in self.params.iter().flatten() {
            let binding = self.endpoint.binding(name)?;
            if !(binding.validate)(value) {
                return Some(err_response(binding.invalid.0, binding.invalid.1));
            }
        }
        None
    }
}

/// The row that owns `(method, path)`, with its bound parameters.
///
/// The method is part of the match, never a filter applied afterwards: a
/// literal write row must not shadow a wildcard read row, so `GET
/// /api/app-installations/upload` finds the show row with id `upload` even
/// though a `POST /api/app-installations/upload` row exists. `HEAD` resolves
/// to the `GET` row: the read arms serve both and `send` strips the body.
pub(super) fn resolve<'p>(method: &str, path: &'p str) -> Option<Bound<'p>> {
    let wanted = if method == "HEAD" { "GET" } else { method };
    ENDPOINTS
        .iter()
        .filter(|endpoint| endpoint.method == wanted)
        .find_map(|endpoint| bind(endpoint, path))
}

/// [`resolve`], or the first row that owns the path when none names the
/// method. The write dispatcher uses this to keep a table-owned path
/// answering `405` (after the request method's own admission) instead of
/// falling through to the legacy `404`. The returned row's method is *not*
/// the request's; the caller must check.
pub(super) fn resolve_or_path<'p>(method: &str, path: &'p str) -> Option<Bound<'p>> {
    resolve(method, path).or_else(|| {
        ENDPOINTS
            .iter()
            .filter(|endpoint| endpoint.method != "GET")
            .find_map(|endpoint| bind(endpoint, path))
    })
}

fn bind<'p>(endpoint: &'static Endpoint, path: &'p str) -> Option<Bound<'p>> {
    let mut want = endpoint.pattern.split('/');
    let mut got = path.split('/');
    let mut params = [None; MAX_PARAMS];
    let mut bound = 0;
    loop {
        match (want.next(), got.next()) {
            (None, None) => break,
            (Some(slot), Some(segment)) => {
                // A slot is recognised by its own spelling, never by the
                // request segment: a segment that literally reads `{tag}`
                // must still bind the parameter and face its validator.
                match slot
                    .strip_prefix('{')
                    .and_then(|slot| slot.strip_suffix('}'))
                {
                    Some(name) => {
                        let binding = endpoint.binding(name)?;
                        if segment.is_empty() && !binding.allow_empty {
                            return None;
                        }
                        if bound == MAX_PARAMS {
                            return None;
                        }
                        params[bound] = Some((binding.name, segment));
                        bound += 1;
                    }
                    None if slot == segment => {}
                    None => return None,
                }
            }
            _ => return None,
        }
    }
    Some(Bound { endpoint, params })
}

/// The class of `(method, path)`, or `None` when no row declares that method
/// for the path. `route_class` falls through to the older table on `None`, so a
/// migrated path keeps the class it had for every method the row does not name.
pub(super) fn class_of(method: &str, path: &str) -> Option<RouteClass> {
    resolve(method, path).map(|bound| bound.endpoint.class)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_row_is_declared_twice() {
        for (index, row) in ENDPOINTS.iter().enumerate() {
            assert!(
                !ENDPOINTS[index + 1..]
                    .iter()
                    .any(|other| other.pattern == row.pattern && other.method == row.method),
                "{} is declared once",
                row.pattern
            );
        }
    }

    #[test]
    fn every_row_binds_its_own_pattern() {
        for row in ENDPOINTS {
            let probe = row
                .pattern
                .replace("{id}", "inst-1")
                .replace("{tag}", "screen")
                .replace("{alias}", "swe-1")
                .replace("{artifact}", "art-1")
                .replace("{version}", "1")
                .replace("{key}", "cadence")
                .replace("{issue}", "CAD-1")
                .replace("{item}", "item-1");
            let bound = resolve(row.method, &probe).expect("a declared pattern resolves");
            if bound.endpoint.id != row.id {
                // `GET /api/app-installations/{id}` and the POST rows share a
                // prefix; the probe must resolve to the row that declares it.
                panic!("{probe} resolved to {:?}", bound.endpoint.id);
            }
            assert!(bound.invalid().is_none(), "{probe}");
        }
    }

    #[test]
    fn catalog_recovery_wins_the_real_overlap() {
        // The one pair where declaration order decides.
        let bound = resolve("POST", "/api/app-installations/migrations/upgrade/recover")
            .expect("the overlap resolves");
        assert_eq!(bound.endpoint.id, RouteId::CatalogRecover);
        assert_eq!(bound.get("id"), Some("upgrade"));
    }

    #[test]
    fn the_explorer_keeps_its_empty_id_refusal() {
        let bound = resolve("POST", "/api/app-installations//remove").expect("an empty id binds");
        assert_eq!(bound.endpoint.id, RouteId::ExplorerRemove);
        let response = bound.invalid().expect("an empty id is invalid");
        assert_eq!(response.status_code().0, 400);
    }

    #[test]
    fn a_segment_spelling_a_slot_still_binds_and_validates() {
        // `%7Btag%7D` decodes to this at ingress; the slot must bind it and
        // the tag validator must refuse it, not skip validation.
        let bound = resolve("POST", "/api/app-installations/i/screens/{tag}/mount")
            .expect("the mount row binds");
        assert_eq!(bound.get("tag"), Some("{tag}"));
        assert_eq!(bound.invalid().expect("invalid tag").status_code().0, 404);
        let bound = resolve("POST", "/api/app-installations/{id}/remove").expect("the row binds");
        assert_eq!(bound.get("id"), Some("{id}"));
    }

    #[test]
    fn the_mount_refuses_a_bad_id_and_tag() {
        for path in [
            "/api/app-installations/bad.id/screens/screen/mount",
            "/api/app-installations/inst-1/screens/Bad_Tag/mount",
        ] {
            let bound = resolve("POST", path).expect("the mount row binds");
            let response = bound.invalid().expect("the value is invalid");
            assert_eq!(response.status_code().0, 404, "{path}");
        }
    }

    #[test]
    fn an_extra_segment_is_no_row_at_all() {
        assert!(resolve(
            "POST",
            "/api/app-installations/inst-1/update-check/update-check"
        )
        .is_none());
        assert!(resolve("POST", "/api/app-installations/inst-1/restore/restore").is_none());
    }

    #[test]
    fn a_literal_write_row_never_shadows_the_show_read() {
        // `GET /api/app-installations/upload` is the show row with id
        // `upload` today; the POST upload row must not take it.
        let bound = resolve("GET", "/api/app-installations/upload").expect("a read row");
        assert_eq!(bound.endpoint.id, RouteId::WorkspaceShow);
        assert_eq!(bound.get("id"), Some("upload"));
        let bound = resolve("POST", "/api/app-installations/upload").expect("a write row");
        assert_eq!(bound.endpoint.id, RouteId::WorkspaceUpload);
    }

    #[test]
    fn head_resolves_to_the_get_row() {
        for path in [
            "/api/app-installations",
            "/api/app-installations/inst-1",
            "/api/app-installations/inst-1/conversations",
        ] {
            let get = resolve("GET", path).expect("a read row");
            let head = resolve("HEAD", path).expect("HEAD follows GET");
            assert_eq!(head.endpoint.id, get.endpoint.id, "{path}");
            assert_eq!(head.endpoint.class, get.endpoint.class, "{path}");
        }
    }

    #[test]
    fn a_wrong_write_method_still_resolves_the_path() {
        // A table-owned path with the wrong write method must reach the
        // dispatcher's mismatch answer, not fall through to a legacy 404.
        let bound = resolve_or_path("PATCH", "/api/app-installations/inst-1/remove")
            .expect("the path is owned");
        assert_eq!(bound.endpoint.method, "POST");
        assert_eq!(bound.endpoint.id, RouteId::ExplorerRemove);
        assert!(resolve("PATCH", "/api/app-installations/inst-1/remove").is_none());
        // A read-only pattern has no write row: the fallback must not borrow
        // the GET row, or a bare POST would answer 405 instead of the
        // admitted `404 no such write route`.
        assert!(resolve_or_path("POST", "/api/app-installations/inst-1").is_none());
    }

    /// CAD-1950: the policy write owns one project key and answers the read
    /// arms' grammar for it — a key outside the tracker's spelling never
    /// reaches the writer.
    #[test]
    fn the_policy_write_binds_one_project_key() {
        let bound = resolve("POST", "/api/projects/cadence/policy").expect("the row binds");
        assert_eq!(bound.endpoint.id, RouteId::ProjectPolicy);
        assert_eq!(bound.endpoint.class, RouteClass::OperatorOnly);
        assert_eq!(bound.get("key"), Some("cadence"));
        assert!(bound.invalid().is_none());

        let bound = resolve("POST", "/api/projects/Bad_Key/policy").expect("the row binds");
        assert_eq!(bound.invalid().expect("invalid key").status_code().0, 400);
        // The path is owned, so a GET reaches the dispatcher's 405 rather
        // than falling through to a legacy route.
        let bound = resolve_or_path("GET", "/api/projects/cadence/policy").expect("owned");
        assert_eq!(bound.endpoint.method, "POST");
    }

    #[test]
    fn the_project_create_row_is_post_operator_only_and_leaves_get_unaffected() {
        let bound = resolve("POST", "/api/projects").expect("POST /api/projects resolves");
        assert_eq!(bound.endpoint.id, RouteId::ProjectCreate);
        assert_eq!(bound.endpoint.class, RouteClass::OperatorOnly);
        assert!(bound.invalid().is_none());

        assert!(resolve("GET", "/api/projects").is_none());
        assert!(resolve("HEAD", "/api/projects").is_none());

        let wrong_method = resolve_or_path("PATCH", "/api/projects").expect("owned write path");
        assert_eq!(wrong_method.endpoint.id, RouteId::ProjectCreate);
        assert_eq!(wrong_method.endpoint.method, "POST");
    }

    #[test]
    fn the_agent_detail_keeps_its_alias_grammar() {
        let bound = resolve("GET", "/api/agents/swe-1.high").expect("a valid alias binds");
        assert_eq!(bound.endpoint.id, RouteId::AgentDetail);
        assert_eq!(bound.get("alias"), Some("swe-1.high"));
        assert!(bound.invalid().is_none());

        // Empty and illegal aliases bind and answer the arm's own 400.
        for path in [
            "/api/agents/",
            "/api/agents/bad alias",
            "/api/agents/with%20space",
        ] {
            let Some(bound) = resolve("GET", path) else {
                continue; // `%20` decodes to a space before this point.
            };
            let response = bound.invalid().expect("the alias is invalid");
            assert_eq!(response.status_code().0, 400, "{path}");
        }
        let bound = resolve("GET", "/api/agents/").expect("an empty alias binds");
        assert_eq!(bound.invalid().expect("invalid").status_code().0, 400);
        let long = format!("/api/agents/{}", "a".repeat(81));
        assert_eq!(
            resolve("GET", &long)
                .expect("binds")
                .invalid()
                .expect("invalid")
                .status_code()
                .0,
            400
        );
    }

    /// `CallerScoped` as a read means "no guard beyond the generic gate"; that
    /// is a decision per row, so the set that relies on it is pinned here.
    #[test]
    fn only_the_agent_detail_row_is_gate_only() {
        let gate_only: Vec<RouteId> = ENDPOINTS
            .iter()
            .filter(|row| row.method == "GET" && row.class == RouteClass::CallerScoped)
            .map(|row| row.id)
            .collect();
        assert_eq!(
            gate_only,
            vec![RouteId::AgentDetail, RouteId::ProjectFinancialsGet]
        );
    }

    #[test]
    fn business_and_financial_routes_pin_operator_only_approvals() {
        for (method, path) in [
            ("PATCH", "/api/projects/brand"),
            ("POST", "/api/projects/brand/milestones"),
            ("POST", "/api/issues/MKT-1/deliverable/decide"),
            ("POST", "/api/projects/brand/financials/budget"),
            (
                "POST",
                "/api/projects/brand/financials/variations/v1/approve",
            ),
            ("POST", "/api/projects/brand/financials/quotations/q1/award"),
            (
                "POST",
                "/api/projects/brand/financials/quotations/q1/advance",
            ),
            ("POST", "/api/projects/brand/financials/invoices/i1/draft"),
            ("POST", "/api/projects/brand/financials/bills/b1/approve"),
            ("POST", "/api/projects/brand/financials/vendors"),
            ("POST", "/api/projects/brand/share-links"),
            ("POST", "/api/projects/brand/share-links/s1/revoke"),
        ] {
            assert_eq!(
                class_of(method, path),
                Some(RouteClass::OperatorOnly),
                "{method} {path} must be OperatorOnly"
            );
        }
        for (method, path) in [
            ("POST", "/api/issues/MKT-1/deliverable/submit"),
            ("POST", "/api/projects/brand/financials/variations"),
            ("POST", "/api/projects/brand/financials/quotations"),
            ("POST", "/api/projects/brand/financials/invoices"),
        ] {
            assert_eq!(
                class_of(method, path),
                Some(RouteClass::AgentAllowed),
                "{method} {path} must be AgentAllowed"
            );
        }
        assert_eq!(
            class_of("GET", "/api/projects/brand/financials"),
            Some(RouteClass::CallerScoped)
        );
    }

    #[test]
    fn the_read_rows_keep_their_classes() {
        assert_eq!(
            resolve("GET", "/api/app-installations").map(|b| b.endpoint.class),
            Some(RouteClass::OperatorOnly)
        );
        assert_eq!(
            resolve("GET", "/api/app-installations/i").map(|b| b.endpoint.class),
            Some(RouteClass::ScreenRead)
        );
        assert_eq!(
            resolve("GET", "/api/app-installations/i/conversations").map(|b| b.endpoint.class),
            Some(RouteClass::OperatorOnly)
        );
        // The show pattern has no write row: a bare POST is not a row.
        assert!(resolve("POST", "/api/app-installations/i").is_none());
    }

    #[test]
    fn the_class_is_method_sensitive_and_session_is_post_only() {
        for (path, class) in [
            ("/api/session", RouteClass::Session),
            (
                "/api/app-installations/inst-1/remove",
                RouteClass::OperatorOnly,
            ),
            ("/api/app-favorites", RouteClass::AgentAllowed),
            (
                "/api/app-installations/inst-1/screens/screen/mount",
                RouteClass::ScreenRead,
            ),
        ] {
            assert_eq!(class_of("POST", path), Some(class), "{path}");
            assert_eq!(class_of("PUT", path), None, "{path}");
        }
    }
}
