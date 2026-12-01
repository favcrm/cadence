//! Hosted status reads and local-only routine refusals.

use serde_json::Map;

use super::{unavailable, unsupported, Built, Ctx, Result, RoutineAction};

pub(super) fn status(group: Option<&str>, all: bool, watch: Option<u64>) -> Result<Built> {
    if watch.is_some() {
        return Err(unsupported(
            "status",
            "--watch",
            "it polls a local render loop; run remote status without it",
        ));
    }
    if group.is_some() {
        return Err(unsupported(
            "status",
            "--group",
            "the remote status is the whole board agent list, not a group view",
        ));
    }
    if all {
        return Err(unsupported(
            "status",
            "--all",
            "the remote status already lists every board agent",
        ));
    }
    Ok(("status", Map::new()))
}

pub(super) fn routine(action: &RoutineAction, ctx: &Ctx<'_>) -> Result<Built> {
    if action.uses_local_script() {
        return Err(unsupported(
            "routine",
            "--script",
            "local workspace shell scripts cannot run in hosted Cloudflare Workers; run against a local workspace daemon (`cadence routine ...` without `--org`) or wait for hosted routine Worker routes",
        ));
    }
    Err(unavailable(ctx.command_path))
}
