//! Hosted project requests.

use serde_json::{json, Map};

use super::{unsupported, Built, Error, ProjectCmd, Result};

pub(super) fn build(action: &ProjectCmd) -> Result<Built> {
    let mut args = Map::new();
    let verb = match action {
        // CAD-1999: `cadence project new` on a hosted org registers an
        // empty project — its key, its human-readable name and an optional
        // issue-id prefix. The local-only flags register a git checkout and
        // seed its PROJECT.md, which a hosted org has no path to, so they
        // refuse before a request exists rather than being dropped. The
        // name is required and sent as given: the registry keeps it
        // distinct from the key (the key is lower-case, the name is the
        // human label).
        ProjectCmd::New {
            key,
            name,
            repo,
            prefix,
            goal,
            agents,
            issue,
            visibility,
            grants,
            preset,
            client,
            target_date,
            financials,
        } => {
            // CAD-1950: the hosted create contract is `{key, name, prefix?}`
            // and records no access policy. Accepting the flags here would
            // drop them silently, so they refuse before a request exists —
            // the same rule the local-only flags above follow. `--visibility`
            // is checked by presence, not value: even the local default
            // spelled out on the command line is a request this verb cannot
            // honour. The policy is set afterwards with
            // `issue project policy`, which is hosted.
            if visibility.is_some() || !grants.is_empty() {
                return Err(Error::rejected(
                    "remote `project new` records no access policy — --visibility \
                     and --grant are local-only; create the project, then set its \
                     policy with `cadence issue project policy`; nothing was sent",
                ));
            }
            let mut local = Vec::new();
            if repo.is_some() {
                local.push("--repo");
            }
            if goal.is_some() {
                local.push("--goal");
            }
            if !agents.is_empty() {
                local.push("--agent");
            }
            if issue.is_some() {
                local.push("--issue");
            }
            if preset.is_some() {
                local.push("--preset");
            }
            if client.is_some() {
                local.push("--client");
            }
            if target_date.is_some() {
                local.push("--target-date");
            }
            if financials.is_some() {
                local.push("--financials");
            }
            if !local.is_empty() {
                return Err(Error::rejected(format!(
                    "remote `project new` does not support {} — it registers an \
                     empty hosted project, not a repo checkout or a seeded \
                     PROJECT.md; nothing was sent",
                    local.join(" ")
                )));
            }
            let name = name.as_deref().map(str::trim).unwrap_or_default();
            if name.is_empty() {
                return Err(Error::rejected(
                    "remote `project new` needs --name <human name> — the hosted \
                     registry keeps it beside the key; nothing was sent",
                ));
            }
            if name.len() > 200 {
                return Err(Error::rejected(
                    "remote `project new` --name must be at most 200 bytes — \
                     nothing was sent",
                ));
            }
            args.insert("key".into(), json!(key));
            args.insert("name".into(), json!(name));
            if let Some(prefix) = prefix {
                args.insert("prefix".into(), json!(prefix));
            }
            "project_new"
        }
        ProjectCmd::Ls {
            sort,
            limit,
            fields,
            archived,
            json: _,
        } => {
            for (flag, present) in [
                ("--sort", sort.is_some()),
                ("--limit", limit.is_some()),
                ("--fields", !fields.is_empty()),
                ("--archived", *archived),
            ] {
                if present {
                    return Err(unsupported(
                        "project ls",
                        flag,
                        "the hosted project read returns the active registry as it is; \
                         sorting, truncating, field selection and archived filters are local transforms",
                    ));
                }
            }
            "project_ls"
        }
        ProjectCmd::Edit { .. } | ProjectCmd::Schema { .. } | ProjectCmd::Financials { .. } => {
            return Err(unsupported(
                "project edit/financials",
                "remote org",
                "hosted project edit and financials ship in AOS-842; run locally or via the board",
            ));
        }
        ProjectCmd::Archive { .. } | ProjectCmd::Restore { .. } => {
            return Err(unsupported(
                "project archive/restore",
                "remote org",
                "project archive and restore on a hosted org run via the hosted board or /api/projects/<key>/{archive,restore}",
            ));
        }
    };
    Ok((verb, args))
}
