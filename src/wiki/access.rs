use super::*;

/// CAD-2187: the project a wiki path names, when it names one.
///
/// Both `projects/<key>/…` and the virtual
/// `agents/<alias>/memory/<key>/…` view carry the project's policy.
/// `global/` names no project.
pub(super) fn project_of_path(path: &str) -> Option<&str> {
    let rest = if let Some(rest) = path.strip_prefix("projects/") {
        rest
    } else {
        let (_, rest) = path.strip_prefix("agents/")?.split_once('/')?;
        rest.strip_prefix("memory/")?
    };
    let (key, _) = rest.split_once('/').unwrap_or((rest, ""));
    (!key.is_empty()).then_some(key)
}

/// This caller's spelling in a project policy — the one the board writes.
pub(super) fn policy_spelling(caller: &Caller) -> String {
    match caller {
        Caller::Operator => "operator".to_string(),
        Caller::Agent { alias, .. } => format!("agents/{alias}"),
        Caller::User(handle) => format!("users/{handle}"),
        // The policy knows `operator`, `users/`, `agents/` and `service/`.
        // A public caller is none of those, but a project with no policy or a
        // workspace-visible one admits everyone — `service/public` carries that
        // meaning, where the unknown spelling `public` would deny every project.
        Caller::Public => "service/public".to_string(),
    }
}

/// CAD-2187: a project's pages answer only to callers its policy admits.
///
/// This lives in the store rather than in a route because every read
/// arrives here — file, listing, history, transfer export, the board's
/// envelope relay, the CLI — so a new surface cannot forget it, which is the
/// way a per-route check fails. The refusal is worded exactly as a missing
/// page, so it cannot be used to ask whether a project exists; an unreadable
/// tracker yields an empty set and therefore refuses every project page,
/// while `global` is untouched.
pub(super) fn admitted(pm: &Pm, caller: &Caller, path: &str) -> bool {
    let Some(project) = project_of_path(path) else {
        return true;
    };
    admitted_project(pm, caller, project)
}

pub(super) fn admitted_project(pm: &Pm, caller: &Caller, project: &str) -> bool {
    crate::project_policy::readable(pm, &policy_spelling(caller)).contains(project)
}

/// The refusal a page read gives, worded as the store's own missing-file one.
pub(super) fn no_such_page(path: &str) -> Error {
    Error::rejected(format!("wiki read '{path}': no such file"))
}

/// The refusal a listing gives, worded as the store's own missing-directory one.
pub(super) fn no_such_directory(path: &str) -> Error {
    Error::rejected(format!("wiki ls '{path}': no such directory"))
}

/// The export path's name for [`admitted`]: `transfer` is a child module, so
/// it reaches the store's project gate through this instead of re-deriving it.
pub(crate) fn admitted_for_export(pm: &Pm, caller: &Caller, path: &str) -> Result<()> {
    if admitted(pm, caller, path) {
        Ok(())
    } else {
        Err(no_such_page(path))
    }
}

/// Who the daemon derived from the connection — never a request
/// field. `wiki_as` on an operator connection produces the same
/// variants for the board's relayed callers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// Positive operator proof.
    Operator,
    /// A registered agent; `project` is its cwd's tracker project
    /// ([`crate::issue::project::key_for_cwd`]) — `None` when the cwd
    /// is no project's repo.
    Agent {
        alias: String,
        project: Option<String>,
    },
    /// A named board session's handle (the board relays
    /// `user:<author>`).
    User(String),
    /// An unattributed board peer: reads the shared tree only.
    Public,
}

impl Caller {
    /// The `Actor:` trailer line this caller stamps — the same label
    /// `Actor: <who>` carries everywhere else.
    pub fn actor(&self) -> String {
        match self {
            Caller::Operator => "operator".to_string(),
            Caller::Agent { alias, .. } => alias.clone(),
            Caller::User(u) => format!("{u} (ui)"),
            Caller::Public => "anonymous (ui)".to_string(),
        }
    }
}

/// What an op wants to do — reads are `ls`/`read`/`search`/`history`;
/// everything that lands a commit is `Write`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Read,
    Write,
    /// `wiki rm`, and the source of `wiki mv`; uses the same namespace grant
    /// as writing a page. Shared wiki collaboration includes moving/deleting.
    Remove,
}

impl Op {
    fn as_str(self) -> &'static str {
        match self {
            Op::Read => "read",
            Op::Write => "write",
            Op::Remove => "rm",
        }
    }
}

/// The ONE access allowlist: caller × op × path prefix. Everything
/// not listed is refused; every refusal names why. The table test at
/// the bottom of this file is its specification — a change to the
/// policy is a change to the table.
///
/// `segs` are normalized segments (empty = the root, for `ls`).
pub fn allowed(pm: &Pm, caller: &Caller, op: Op, segs: &[&str]) -> Result<()> {
    // CAD-2187: a project the caller's policy does not admit is not a place
    // they can see or change. This check sits in `allowed` — the one function
    // every operation already calls, read and write alike — because a check
    // per route is a list that the next route forgets, and the reviews found
    // five such doors before the gate moved here.
    let project = match segs {
        ["projects", key, ..] | ["agents", _, "memory", key, ..] => Some(*key),
        _ => None,
    };
    if let Some(key) = project {
        if !admitted_project(pm, caller, key) {
            return Err(no_such_page(&segs.join("/")));
        }
    }
    allowed_by_table(caller, op, segs)
}

/// The coarse ACL alone — what every caller was checked against before the
/// project policy existed. Kept separate because a caller that is not reading
/// or writing as itself (the trash scan asking whether the operator *could*
/// write an origin) has no `Pm`-bearing request to consult.
pub(crate) fn allowed_by_table(caller: &Caller, op: Op, segs: &[&str]) -> Result<()> {
    let verb = || format!("wiki {} '/{}' refused", op.as_str(), segs.join("/"));
    let no = |why: &str| -> Result<()> { Err(Error::rejected(format!("{}: {why}", verb()))) };
    // CAD-615: the operator's permission rules. Not a knowledge page,
    // not a profile write, not something the master can put.
    if matches!(op, Op::Write | Op::Remove) && segs == ["agents", "master", "permissions.yaml"] {
        return no(
            "agents/master/permissions.yaml is operator-owned — only a permission decision writes it",
        );
    }
    let top = segs.first().copied().unwrap_or("");
    match top {
        "" => match op {
            Op::Read => Ok(()),
            Op::Write | Op::Remove => no("the wiki root is not writable"),
        },
        "global" => match op {
            Op::Read => Ok(()),
            Op::Write | Op::Remove => {
                if segs.len() == 2
                    && (segs[1].eq_ignore_ascii_case("COMPANY.md")
                        || segs[1].eq_ignore_ascii_case("SOUL.md"))
                {
                    return match caller {
                        Caller::Operator => Ok(()),
                        _ => no(
                            "global/COMPANY.md and global/SOUL.md are owner-managed — only the operator writes them",
                        ),
                    };
                }
                match caller {
                    Caller::Operator => Ok(()),
                    Caller::User(_) if segs.len() > 1 => Ok(()),
                    Caller::User(_) => no("members mutate pages below global/, not the namespace root"),
                    _ => no(
                        "global/ writes are the operator's and a board member's; agents keep their own areas",
                    ),
                }
            }
        },
        "projects" => {
            if segs.len() == 1 {
                return match op {
                    Op::Read => Ok(()),
                    Op::Write | Op::Remove => {
                        no("projects/ itself is not writable — write inside a project")
                    }
                };
            }
            match op {
                Op::Read => Ok(()),
                Op::Write | Op::Remove => match caller {
                    Caller::Operator => Ok(()),
                    Caller::Agent { alias, project } if project.as_deref() == Some(segs[1]) => {
                        let _ = alias;
                        Ok(())
                    }
                    Caller::Agent { project, .. } => no(&format!(
                        "agents write only their own project's folder (this agent's \
                         project: {})",
                        project
                            .as_deref()
                            .unwrap_or("none — no running task, and cwd is no project repo")
                    )),
                    Caller::User(_) => Ok(()),
                    Caller::Public => no(
                        "only the operator, a board member, and the project's own agents write projects/",
                    ),
                },
            }
        }
        "agents" => {
            if segs.len() < 3 {
                // `agents/` and `agents/<a>/` — listing folders.
                return match op {
                    Op::Read => Ok(()),
                    Op::Write | Op::Remove => {
                        no("agent folders are layout — write under knowledge/ instead")
                    }
                };
            }
            let area = segs[2];
            match area {
                "profile" => match op {
                    Op::Read => Ok(()),
                    Op::Write | Op::Remove => no(
                        "profiles are a read-only view of the agent's files — write \
                         through `cadence master edit` (agent_file_write)",
                    ),
                },
                "memory" => match op {
                    Op::Read => Ok(()),
                    Op::Write | Op::Remove => {
                        no("memory/ is a read-only view of the memory store — propose \
                         through `cadence memory`")
                    }
                },
                "knowledge" => match op {
                    Op::Read => Ok(()),
                    Op::Write | Op::Remove => match caller {
                        Caller::Operator => Ok(()),
                        Caller::Agent { alias, .. } if alias == segs[1] => Ok(()),
                        Caller::Agent { .. } => no("an agent writes only its own knowledge/"),
                        _ => no("only the operator and the agent itself write knowledge/"),
                    },
                },
                _ => no(&format!(
                    "agents/<a>/ holds profile/, knowledge/ and memory/ — not '{area}/'"
                )),
            }
        }
        "users" => {
            if segs.len() == 1 {
                return match (op, caller) {
                    (Op::Read, Caller::Operator | Caller::User(_)) => Ok(()),
                    (Op::Read, _) => no("users/ is private — only a member sees own entry"),
                    (Op::Write | Op::Remove, _) => no("users/ itself is not writable"),
                };
            }
            match caller {
                Caller::Operator => Ok(()),
                Caller::User(u) if u == segs[1] => Ok(()),
                Caller::User(_) => no("users/<u>/ is private to its member"),
                _ => no("users/<u>/ is private — the member and the operator may enter"),
            }
        }
        other => no(&format!(
            "'{other}/' is not a wiki root — the roots are global/, projects/<key>/, \
             agents/<alias>/ and users/<u>/"
        )),
    }
}
