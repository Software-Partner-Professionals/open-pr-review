# Local ledger 1

This additive interface to [Contract 1](contract.md) accepts trusted synthetic
observations only. It never dispatches, retries, contacts a service, exports
analytics or approves a change. The coordinator supplies a closed JSON request
to `review-loop CONFIG REQUEST --ledger FILE`. It reads one JSON response
after commit. Exit 0 acknowledges a command. Only a durable round result
can state a verdict. Exit 2 with no result means unverified. Stop and
reconcile local evidence before proceeding.

Use one private operator-controlled SQLite file outside the proposed change
for every worktree of a repository. Pin its absolute path and returned
history ID separately. Both history commands require a direct file path.
If the filename is a symbolic link, follow the [upgrade instructions](setup.md)
before resuming. Use distinct files and exact policy aliases for other
repositories. Keep directories stable, restrict access to the operator and
never use an input from the change as a request. Supply only opaque synthetic
IDs and measurements. Even an ID must never encode credentials or content.
Keep working previews, delivery references and reversible frozen briefs in
separate private storage under product retention rules. This interface retains
none of them. A missing preview grants no evidence.

## Producer and readers

The trusted fixture coordinator initializes a new file once or adopts a
validated copy of an existing smoke history. It opens a round using the
same planner and smoke assertions. The ledger freezes sanitized assignments
and checks. Read the obligations and their settings from opened.assignments.
Only after all checks pass with a complete inventory does opened.jobs map
those assignments to round-specific jobs. A failed or skipped check keeps
this map empty. A reviewer cannot be a known author of the change in any
earlier round. A failed assertion identifies its finding by scope, check,
operation, source and governing revisions. Changing a rule on the same
path cannot overwrite the earlier objection.
Only the ledger derives coverage, costs and the final close.
The agent reads the saved close and the current change account separately.
No reader may infer a verdict from an open round. On restart inspect before
doing anything else. Never reinitialize to recover. Reconcile all later
attempts before restoring a verified backup. Keep the original file.

Keep schema 1 owner and events, old check-only results, skill release,
comparison IDs, plan, smoke and Frozen brief 1 unchanged. Old smoke commands
remain isolated observations with zero spending. They cannot resolve ledger
objections or authorize dispatch. Older installations may still append
complete smoke observations. Use this reader for ledger results. Preserve
the additional integrity record when rolling back. An incompatible,
truncated or contradictory history must stop processing. Before sealing
an older smoke group, check its version, limits, identities, scopes and
evidence. Recompute the assertions from their recorded measurements and
compare the entire expected close, including consequences and actions.
This tests internal consistency. A legacy file has no independent proof
that a complete group was never removed before adoption. Require binary
event ID comparison. Abort conflicting writes and check the ordered log
again before committing so a replacement constraint cannot drop evidence.

The local smoke command still shows the operator the mismatched item IDs.
Before a new SQLite write, replace each observed extra in a same_items
check and its blocker with its digest, preserving duplicates. Ledger
inspection also masks extras in legacy smoke events. Old files and older
writers can contain the original IDs. Keep them private during rollback.

## Acceptance cases

1. Reopen without a catalog and recover the exact comparison, versions,
   roles, instruction pins, jobs, executions and check and usage records.
2. Interrupt an attempt write. Neither half may survive. After commit,
   recover its entire hold and require an authorized retry with a new ID.
   Repeating an event is harmless and conflicting data fails.
3. Keep a missing reply held. Settle 200 USD cents for 150 twice, also
   under a new ID. Only 50 cents become available. Report estimates,
   confirmed charges, unknowns and overruns separately.
4. Reject extraneous fields. Check stored bytes for paths, document copy,
   prompt text, responses, private links, credentials and commercial terms.
5. Close two rounds without findings. Recover clean 1/1 and incomplete
   0/1 with scope maps and reasons. A missing or changed close cannot pass.
6. Race reservations across worktrees. Interrupt receipt, finding, source
   and close writes. Restart after the first Batch receipt. Replay both
   backwards with new IDs. Count each execution, source and adjustment once.
7. Recover a failed check without an execution. Retain its blocker across
   pushes. Two mandatory assignments sharing one role need two assessments.
   A Batch evaluation, wrong scope, refusal or timeout cannot substitute.
8. Compare profile revisions, effective settings, missing and zero usage,
   failures, independent judgments, verified omissions, credit and later
   observations from committed events alone. Unknown follow-up stays pending.
9. Reconstruct Marketing, Business and Product assignments on documents
   alone. Count only reviewer charges against the budget.

## Try a restart

Continue after the [offline install](setup.md). Use a new disposable
repository file for this example. The example uses jq to prepare requests.
The executable uses Rust alone.

```sh
umask 077
db="$work/example.sqlite"
req="$work/request.json"
ledger_request() {
    "$review" examples/operator "$req" --ledger "$db"
}
printf '%s\n' '{"schema":1,"op":"init"}' > "$req"
history_id=$(ledger_request | jq -er .history_id)
jq -n --arg id "$history_id" --slurpfile b examples/briefs/three.json \
  '{schema:1,op:"open",history_id:$id,event_id:"open-1",run_id:"run-1",
    round_id:"round-1",author:"author-1",brief:$b[0]}' > "$req"
ledger_request
jq -n --arg id "$history_id" \
  '{schema:1,op:"reserve",history_id:$id,event_id:"reserve-1",round_id:"round-1",
    assignment:"logic",reviewer:"reviewer-1",execution:"exec-1",
    reservation_cents:200,token_limit:1500,batch:null,retry:null}' > "$req"
ledger_request
jq -n --arg id "$history_id" \
  '{schema:1,op:"inspect",history_id:$id,round_id:"round-1"}' > "$req"
ledger_request | jq '{state,dispatch,account}'
```

Expect unverified, dispatch false, one attempt, 200 cents held and 300
remaining. Inspect neither sends nor schedules a retry. The hold and the
request and token limits persist across worktrees and pushes. The trusted
caller keeps the history ID, round ID, execution IDs and event IDs across
processes. Only `init` and the separate smoke writer can create a file.
A new file gets a different ID. The ordered event count and digest detect
missing or changed committed data, including the last row. They cannot
detect replacement with a complete older backup or deliberate rewriting
of both the file and digest by its owner. Keep a single authoritative copy.

## Commands

Use the [opaque IDs](setup.md#configure-another-product) and unique JSON
keys from Contract 1. Every request has `schema` equal to 1 and `op`.
Only `init` stops there. Add `history_id` and `round_id` to all others.
For all mutations after initialization include a unique `event_id`.
Use the following additional fields. Run the
[Rust integration cases](../../tests/ledger.rs) with
`cargo test --offline --locked --test ledger` for executable examples.

| Operation | Additional fields and rules |
| --- | --- |
| init | Initialize once or validate and seal a complete smoke copy. Save the returned history ID. |
| inspect | Read the round, historical result, current attempts and account for its change, findings and round events. Use the same repository alias. No current catalog is needed. |
| open | Supply run_id, author, brief (a complete smoke input) and optional workload. Use a new round ID. Close any prior round for this change first. Checks run locally. Persist even a failed or skipped check. |
| reserve | Supply assignment, execution, reviewer, reservation_cents, token_limit, batch and retry. Both bounds are positive. Allow for input and maximum output. Use null for Sync batch, otherwise an object with batch_id and request_id. Use null for the first retry field, then an object with previous execution ID under previous and a distinct approval ID under approval. |
| finish | Supply one normalized receipt as specified below. Send no response text. |
| reconcile | Supply execution, evidence, predecessor, actor, status and cents. The evidence ID identifies an individual charge confirmation. Use the preceding evidence ID or null. Use confirmed with a nonnegative amount including zero. Only actor owner can use written_off with null cents and an additional reason ID. This counts the whole reservation against the cap and leaves the charge unknown. |
| assess | Supply origin (run ID), finding_id, verifier, role, evidence, verification_minutes, triage_minutes, judgment and predecessor. Use confirmed, rejected, omission or pending. A correction cites the preceding assessment evidence ID. The first uses null. |
| observe | Supply origin, finding_id, verifier, role, evidence, verification_minutes, pattern (versioned requirement and mechanism key), outcome, regression_check (ID or null) and window_days. Use verified_fix, still_present, recurrence, regression or unknown. Only attach an approved attribution object with category (defect, incident, complaint or rework), reference and approval IDs after independent attribution. |
| close | Derive the result from committed records. Close on early stops too. |

The optional workload accepts product, area, language, risk, complexity,
inventory (complete, partial or unknown), added_lines, removed_lines,
context_tokens, context_bytes, skipped and inapplicable role ID lists and
author_model (id, revision and verification reference). The default inventory
uses the trusted caller's full declaration under Contract 1. An explicit
partial or unknown inventory prevents reservation and leaves an inventory
gap at close. Measurements describe the synthetic
workload. They cannot prove an omitted input was reviewed.

For change type, the trusted policy uses `code` for source and `campaign`,
`offer` and `requirement` for documents. A combination of source and
document types is mixed. Preserve every artifact ID. If any ID is outside
these categories, report the change type as unknown.

### Independent verification

Use nonnegative integers for verification_minutes, triage_minutes and
window_days. Preserve unavailable measurements as unknown, unsupported
or inapplicable. Zero means measured zero.

For judgment `omission`, include an `omission` object with the original
round_id and a nonempty list of executions. Identify completed reviews of
that comparison whose assessed scope included the missed defect. The
independent verifier supplies the evidence for that match. A failed
attempt or an execution that reported or disputed this finding cannot
qualify. For a new finding, also supply rule, location, mechanism and
consequence IDs in the object. For example, after an empty assessment
of a single mandatory assignment, use this object in an assess request.

```json
{"round_id":"round-1","executions":["exec-1"],"rule":"total-calls","location":"loc1","mechanism":"excess-retry","consequence":"fourth-call"}
```

An omission may include the same approved attribution as observe. Record
the decision in the open round, including when a later investigation
identifies an earlier miss. The finding and assessment commit together.
Preserve the original response and coverage. The omission blocks the
handoff without a fictitious source or reviewer credit. A later fix
cannot reinstate the affected clean result. A separate confirmed judgment
is needed to award credit to any actual reporting sources.
If another execution disputed this defect, preserve that dissent and
record the omission against the execution that missed it. The original
comparison remains the subject even when verification happens later.
For a known finding, use its origin run even if a different run missed
it on the same change and comparison. For a new finding, use the run
of the missed round as its origin.
If another reviewer identified the same defect, an intermediate clean
result can remain valid. It must already have the missed executions'
receipts and independent proof of a fix after the missed round. Replay
must still uphold that proof. The missed comparison itself stays affected.

### Receipt fields

* Copy execution, job, assignment, purpose, comparison_id, mode and batch
  from the attempt. Include provider_result, observed_model and
  observed_revision (IDs or null) and effective settings. Use a missing
  value marker when settings are unavailable. Record dispatch as sent,
  uncertain or not_sent. Record outcome as assessed, refused, truncated,
  timeout, cancelled, failed, expired, obsolete or invalid. Supply the
  optional stop_reason ID (for example queue_deadline). Missing failure
  reasons remain unknown. Supply scope
  as delivered ID list. An assessment must contain every assigned scope
  exactly once. Store it in assignment order so reordering alone preserves
  the receipt identity. Only a sent, explicitly assessed, matching Sync
  review with complete scope can cover a mandatory assignment.
* Supply usage with input, output, cached, reasoning and total tokens,
  overlap (boolean), queue_ms, processing_ms, elapsed_ms, feedback_ms,
  subscription_cents, infrastructure_cents and local. For local measurements
  use an object with weights, quantization, runtime, hardware_class (cpu,
  gpu, accelerator or unknown) and compute_ms. Use nonnegative integer
  measurements or the explicit markers unknown, unsupported and inapplicable.
  Input and output are disjoint. With overlap, cached tokens count within
  input and reasoning within output. Count the larger known counter in
  each pair. With no overlap, add all four. An unavailable total keeps at
  least the reserved token limit against the cap. If overlap is unknown,
  require any reported total to cover both pair maxima and reserve the
  sum of all known counters when the total is missing.
* Supply charge with status, cents and evidence. Use unknown with two nulls
  or estimated or confirmed with a nonnegative integer and evidence ID.
  Amounts use USD scale 2 and the attempt's pinned price version.
  Estimates leave the hold intact. Failure or missing reply requires separate
  settlement before release. A matching individual confirmation and receipt
  can arrive in either order. The receipt adds its sources exactly once and
  the confirmed amount applies once. The first confirmation binds the
  authorizing actor in either order. Corrections need fresh evidence and
  can record overruns.
* Supply findings as a list, empty on failures. Each has finding_id, rule,
  location, mechanism, category, consequence ID, evidence, severity (blocker
  or advisory) and position (reported or disputed). Only a defect can be a
  model blocker. Local assertions preserve their own fixed consequences.
  A model may link an advisory source to a check, but cannot supply a
  replacement consequence or submit a check as a model blocker.
  Group only independently matched claims. For a known finding in a
  previous run of this change, explicitly supply origin (original run ID).
  To link just a source, send origin, finding_id, evidence, severity and
  position. Never infer identity from a reused finding ID across runs.
  The finding event retains its initial severity. Each source records its
  own severity. The projection preserves any unresolved reported blocker
  regardless of which position arrived first.
  A verifier must be independent of the authors and reserved reviewers on
  both the original and the observed change, across all runs. This applies
  whether reservation or verification arrives first, including outstanding receipts.
  Opening a new run with a prior verifier as author fails on either change.
  Keep each verification evidence ID distinct from all sources of the
  same finding, including dissent. A collision rejects the later request
  in full, even when it is a delayed receipt. The rejected request
  leaves coverage and outstanding holds unchanged.
  Record judgments and later observations during an open round. A later
  comparison can resolve a blocker with its own distinct evidence.
  Returning to a comparison that closed with an unresolved blocker
  restores it, even when that round inherited the objection without a new
  report. A fix on another version cannot clear that comparison on return.
  An inherited objection can be resolved by direct proof on that comparison.
  Silence on subsequent revisions cannot clear the reopened objection.
  An independent verifier may reject a reported claim with distinct
  evidence, including a report against a previously verified fix. Reopening
  the comparison or recording the fix after rejection cannot revive that
  report. The rejection cannot dismiss an independent observation that
  the issue is still present. A partial or unknown inventory cannot resolve it.
  Contradictory independent observations on one comparison keep both
  evidence IDs and block the handoff in either arrival order. This holds
  even if the original finding was advisory and the only blocker report
  was dismissed. Resolution requires independent evidence on a fresh
  comparison. A recurrence needs a
  currently resolved finding and a distinct change first opened after
  a verified fix. Bind it to the latest still-valid proof on the origin
  change before that first opening. Reaffirming the fix on the same or
  another revision cannot replace that proof. If the evidence is contradicted
  or the original judgment is unverified, keep the observation in pending_recurrences
  and withhold credit. Preserve the objection for independent resolution.

An assessment correction normally replaces the overall judgment. An
independent rejection retracts reports through that assessment across
comparisons, including the original report. One case has narrower scope.
If a later comparison has a new blocker report for the finding and its
own independent verified fix, a rejection on that comparison dismisses
only its reports through the rejection. The fix must already exist or be
recorded in the deciding round. The original judgment still applies on
return to the original version. To retract the original finding as a whole,
record the correction on its original comparison with the latest assessment
as predecessor. Keep all source events and give no credit for a dismissed
challenge.

A later confirmation on the original comparison supersedes a general
rejection. It leaves dismissals on other comparisons intact, both for
reviewer credit and for replay of earlier closes. A correction that
withdraws a scoped dismissal must refer to that same comparison. A new
report after the dismissal still requires its own review.
Confirmation requires a blocker report or verified omission that still
applies after the correction. If a scoped dismissal removes the only
support for a prior confirmation, keep its attribution pending. An
independent objection remains active even when the report it concerned
has been dismissed.

Replay every independent observation in sequence, even if a report between
two observations was rejected. A verified fix on a new comparison can
resolve a prior independent objection. Reopening the fixed version leaves
that proof intact. A superseded rejection cannot erase a blocker when
replay later reaches a fix and a return to the defective version.
An earlier close that depended on a withdrawn rejection remains unverified.
Replay reconstructs the exact resolution of each blocker at close. It
checks for later withdrawals and for challenges to that specific fix,
including a fix inherited from an earlier comparison. Apply the withdrawals
throughout the original sequence so a return to a defective comparison
cannot depend on an obsolete rejection.
For an inherited fix, exclude a later challenge to the earlier version
once independently dismissed there. This does not excuse a delayed
receipt from an attempt already outstanding at close, remove an independent
observation, or restore a handoff challenged on its own comparison.
Later repairs cannot supply the evidence missing from that earlier round.
Credit counts distinct reporting reviewer IDs across jobs and retries.
One reviewer can supply several sources for the same discovery. Retain
every attempt and source, including disputes. Credit remains pending
for reports arriving after an assessment. Inspect
unverified_executions and resolve conflicts before attributing shared credit.

### Recovery and limits

A successful reserve records an uncertain attempt and hold together. A
receipt commits all normalized claims and source links with its usage and
charge. An interrupted write yields no partial result. Reuse an identical
command to collect again, including under a fresh event ID. A reused ID with
different data, another receipt for one execution, a reused provider result
or a conflicting settlement stops processing. Inspect before any next action.
Use explicit corrections for later billing evidence. History is local and
append-only. This pilot reader checks the full event stream on each operation.

Apply the tightest round, request, token, spend and absolute deadline limits
across the change. A limit stops new attempts. Record the incomplete close.
The result describes its own round and the financial position at close.
The account includes all executions for the change through the latest
settlement. Its cap_uncertain flag is independent of review coverage.
A late receipt cannot grant coverage to a closed round. For a previously
clean round, inspect returns `state=unverified` and `result=null` while
the change has an open blocker.
The original close stays in events. Resolving a separate objection on
another revision can make an otherwise valid handoff available again.
A late blocker against the original comparison invalidates that handoff
and affected intermediate closes between reservation and receipt. Even
an independent rejection in a later round cannot supply the evidence
missing at the earlier close.
A fresh comparison needs its own complete evidence.
