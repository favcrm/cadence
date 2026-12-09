# Rollout checklist by artifact

Use the block for the artifact being changed. For a new artifact type, copy one
block and fill in its owner, blast radius, order, rollback trigger, rollback and
verification before rollout. Record exact reviewed SHAs/digests and evidence in
the change's ticket; follow the repository's [delivery workflow](../../AGENTS.md#delivery-workflow)
for review, approvals and queueing.

## Shared rollout rules

Ship the smallest artifact that carries the fix. Expand before contract: keep
old and new interfaces working during rollout, then remove the old form only
after consumers have moved. Batch layers that share a restart. For tenant-scoped artifacts, roll out to a
test tenant first and expand in stages only after read-only verification; never
publish to a live account to prove a release.

## AgenticOS Worker (API)

- **Runner:** authorized operator; promotion PR, then the deploy workflow.
- **Blast radius:** all tenants; stateless and immediate.
- **Order:** review and merge the promotion, then dispatch `production-deploy.yml`
  pinned to the promotion merge's second parent (`source_sha`). Use the smallest
  artifact that carries the fix.
- **Rollback trigger / decision:** failed read-only smoke or a production
  regression; operator decides whether to roll back.
- **Rollback:** redeploy the previous `source_sha`.
- **Verify:** run the read-only route smoke first. Any optional canary is only
  on the test account, never a live account; do not publish to prove a release.

## Cadence host binary

- **Runner:** operator, using the supported `cadence update` flow.
- **Blast radius:** one production host (board and daemon).
- **Order:** use the [host release cycle](../RELEASING.md): select the
  exact attested main CI artifact and installed baseline; dispatch `staging.yml`
  manually with their CI run IDs; require successful staging, GitHub
  `production` approval and the matching `production-candidate` receipt.
  Automatic `workflow_run`/scheduled staging deliberately skips promotion.
  Only then hand over [the production update procedure](../../AGENTS.md#production-safety)
  to the operator. Verify `--check` reports the intended available SHA; stop on
  a refusal or stale candidate.
- **Rollback trigger / decision:** update refusal, failed read-only health
  probe, or regression; operator decides whether to restore the previous
  release.
- **Rollback:** restore the previous release symlink through the supported
  operator recovery procedure; do not improvise a state rollback.
- **Verify:** confirm the installed/running build matches the selected SHA,
  then a read-only status/health probe and the ticket's actual affected UI or
  CLI behavior. A release artifact, promotion receipt or running/listed state
  alone is not proof of installation or acceptance. Keep installed and
  operationally verified separate in the ticket. Never publish to a live
  account to prove a release.

### Schema 71 to 72 recovery

For an update from `v0.6.0` (schema 71) to a schema-72 build, have this
procedure at hand **before** starting the update. The running old CLI owns
the update process, so the candidate's newer rollback message is not
available on that first crossing. Record the instance's absolute state
directory, the verified old and new binary paths, and the backup directory
(`--backup-dir` if specified). Keep the schema-72 binary even if the link
is switched back to `v0.6.0`.

If health fails after migration, switching the binary link does not restore
SQLite. The old daemon refuses schema 72. Stop the daemon on that instance,
verify that the pre-update manifest is its schema-71 backup, and confirm that
reverting data to that point is acceptable. Then, from the operator shell:

```sh
"$candidate_binary" --state-dir "$state_dir" restore --force "$pre_update_manifest"
```

Set those variables to the verified absolute paths. Use the schema-72
candidate binary, **not** `cadence` on `PATH`: the old binary cannot verify
the schema-72 safety backup that forced restore must take before replacing
the live store. Restore retains that separate pre-restore backup; writes
after the original backup will not be present in the recovered store.

After restore succeeds, confirm the active release link points to the
previous binary, then start that binary for the same state directory.
Verify the running build, schema 71, SQLite integrity and a known
pre-update record. Keep the failed-state backup. Do not force restore if
the manifest, state directory or schema compatibility cannot be proven.
Rehearsal and scope: CAD-3114.

### Approved project integration target (CAD-1561)

Install the reviewed daemon and matching `enqueue-reviewed` script before
adopting `delivery.integration_branch`. The operator then edits the project's
policy and re-approves it through an operator connection using
`cadence issue project approve-work <key>`. This is separate from source merge
approval and is never performed by the source change itself.

### Hosted review evidence is project-scoped (CAD-2001)

Roll out the tenant server that serves the project-scoped review verbs
(`audit_verdicts_project`, `audit_approval_project`, `audit_approve_project`,
`audit_reviewers_project(_set)`, `audit_identities(_set)`) **before** the
client that sends them, then install the matching `scripts/enqueue-reviewed`.
A client newer than its tenant is refused by name and says so; it never falls
back to the older repo-scoped evidence, and the gate reports that refusal as a
refusal rather than as "no verdicts were filed". The owner records the
workspace identity map (`cadence audit identities set`) and each project's
review set (`cadence audit reviewers set --project <key>`) before a hosted
verdict can count.

Verify read-only requirements report the intended `base_ref`, and run the
guarded enqueue dry-run against the exact head; all remaining review, CI and
approval requirements still apply. Do not change the repository default or
retarget the PR to work around a refusal. Before rolling back to a daemon
without this option, remove it and re-approve the policy; integration-target
delivery then refuses and the repository-default route remains available.

### Current required CI evidence (CAD-1598)

Use `enqueue-reviewed` from the reviewed, merged Cadence revision, not a stale
shared checkout or the repair PR's own unmerged script to authorize that PR.
The script reads every workflow run at the exact head, groups them by
workflow and takes each workflow's current attempt by that attempt's own start
(a re-run keeps its run number, so its start is what orders it). Each required
context is proven by the current pull_request attempt of a workflow whose file
AT THE TRUSTED BASE declares a job with that context's name, so a same-named
check from an unrelated workflow never proves a gate, while a legitimately
separate producer still can. The canonical `ci.yml` attempt must be a
completed success and is the URL the ticket comment names; a context proven by
another workflow's run names that run too. An older cancelled draft may be
superseded; a current failed, pending, missing, ambiguous, mis-bound or
untrusted gate still refuses. Dry-run checks the same proof without posting
evidence or enqueueing. The canonical ticket comment must name the selected
CI URL and the exact head, base and base branch.
For a script-only repair, no daemon restart is needed when
read-only native requirements already supply the matching target binding.

## App bundle

- **Runner:** operator, using the bundle kit's `run.sh`.
- **Blast radius:** one installed app bundle in the selected host/tenant.
- **Order:** verify the reviewed bundle and digest, install to the test tenant
  first, probe it, then expand to further tenants in stages. Ship only the
  smallest artifact that carries the fix.
- **Rollback trigger / decision:** install refusal, failed real probe, or
  regression; operator decides whether to roll back.
- **Rollback:** use the kit's `run.sh rollback` to restore its previous bundle.
- **Verify:** read-only smoke and a real tenant response before expansion; any
  canary action is test-account-only and is never a live publish.

## Shared operator-script preflight

Pinned operator scripts should source `scripts/lib/operator-preflight.sh` and
run every applicable check before their first mutation. It defines functions
only; sourcing it performs no checks or other side effects. Supply the
Cloudflare CLI's verified read-only authentication command to
`preflight_cf_auth`; this repository has no existing `cf` invocation to copy.
Keep expected pins in reviewed script inputs, not inferred from a mutable latest
label. Pass a real, read-only tenant probe command; a state label is not a
probe.

```bash
source "$REPO/scripts/lib/operator-preflight.sh"
preflight_gh_auth || exit 1
preflight_cf_auth "${CF_READ_AUTH[@]}" || exit 1
preflight_sha "$EXPECTED_SHA" "$LIVE_SHA" || exit 1
preflight_digest_set "$EXPECTED_DIGEST" || exit 1
# For scripts that must NOT touch production:
preflight_state_dir "$STATE_DIR" || exit 1
preflight_probe "$CADENCE_BIN" --state-dir "$STATE_DIR" status || exit 1
# Production-targeting scripts omit preflight_state_dir and pin production explicitly.
# Only after every applicable preflight succeeds may the script mutate state.
```

Each refusal prints one plain reason without exposing credentials. Set the
expected SHA to the reviewed full 40-hex commit and the expected digest to the
reviewed artifact digest (not whitespace-only). `preflight_state_dir` is only
for scripts that must not touch production, such as sandbox, staging or
rehearsal scripts. Production-targeting scripts must not call it; they pin the
production state explicitly.

## Post-incident note

For each production miss, add one short paragraph as a comment on its ticket:
what happened, its cause, and the specific rule now preventing recurrence.
Link that ticket here. Keep incident records factual; do not turn an unverified
hypothesis into a rule.
