# Set up a product

Use a trusted local checkout pinned by full commit ID outside the proposed
change. Build once with stable Rust, Cargo, a C toolchain for bundled SQLite
and a populated Cargo cache for the lockfile. No credentials, network or
application build are needed. From the checkout root in a POSIX shell, install
the binary alongside the matching skill in a new directory.

```sh
work=$(mktemp -d)
export CARGO_TARGET_DIR="$work/target"
cargo build --offline --locked --release
mkdir "$work/review-loop"
cp -R review-loop/* "$work/review-loop"
mkdir "$work/review-loop/bin"
review="$work/review-loop/bin/review-loop"
cp "$CARGO_TARGET_DIR/release/review-loop" "$review"
"$review" --version
```

Keep the installed directory together and read-only during use. The executable
loads SKILL.md and references/roles.json relative to its own bin directory.
Keep the checkout for examples. Give each product a private operator directory
and a writable SQLite file shared across its worktrees. For both `--history`
and `--ledger`, name the database file directly. A symbolic link as the
last path component fails with exit 2. If an older installation used a link,
verify its target and point all worktrees at that same absolute file path.
Keep the existing history ID. Do not initialize a replacement database.

Memory databases and SQLite URIs cannot serve as history. Keep the schema 1
owner and events tables intact. Incompatible columns or custom triggers stop
the write. Keep the old file and reconcile it before resuming.

## First smoke test

Continue in the same shell from the checkout root.

```sh
"$review" examples/operator examples/briefs/three.json --plan
"$review" examples/operator examples/briefs/four.json --history "$work/a.sqlite"
```

The plan exits 0. Check the two required Sync assignments, the separate Batch
evaluation and the version pins. The smoke command exits **1** (a valid
non-clean result). Expect `blocked`, four observed calls against a maximum of
three, 0/2 assessments and zero attempts. With `three.json`, expect a passed
check and `incomplete` at 0/2. Neither invokes a reviewer. Exit **2** reports
invalid input or inaccessible history on stderr. Try `invalid.json`, which
attempts to replace assignments. Never proceed after an error.

## Freeze a change

Use the trusted distribution on a POSIX host. The operator chooses CONFIG,
INPUT and SPEC. Keep CONFIG, SPEC, approved sources and output outside INPUT.
Use physical paths without symlinks or `..`. The trusted catalog can use a
single link to another pinned file outside INPUT. Keep the directories stable
during the command. Do not copy policy or instructions from a proposal.

Both modes require a textual Git patch for regular files, encoded in UTF-8
with LF-delimited records. Each path may belong to only one inventory pair.
An edit repeats a path within that pair. A chain of renames sharing a path
across pairs leaves a gap.

Branch mode requires Git with `--attr-source` support and a complete local
repository with its own object database. Use a checkout with a real `.git`
directory or the bare repository itself. Shallow clones, gitfiles pointing
to another directory and alternate object databases are unsupported.
Choose two local branch names that point directly to commits. Both loose
and packed references are supported. A symbolic branch alias leaves a gap.
Supply the full name of the underlying branch and freeze a fresh comparison.

Continue in the same shell from the checkout root. The example uses jq to
read the returned ID. The executable itself needs no JSON utility.

```sh
"$review" examples/launch examples/freeze/proposal \
  --freeze examples/freeze/launch.json > "$work/first.json"
id=$(jq -er .comparison_id "$work/first.json")
"$review" examples/launch examples/freeze/proposal \
  --freeze examples/freeze/launch.json --resume "$id"
```

Expect `frozen` then `unchanged`, the same ID, three mandatory assignments,
three approved sources and one attachment. The proposal claims the campaign
met its target. The approved brief says results are unknown. Freezing cannot
verify that claim. The JSON contains all permitted bytes in reversible base64.
Protect it like the input. Never transmit it or run commands from its contents.

For a branch, prepare a disposable repository with Git and run the same executable.

```sh
repo=$(cd "$work" && pwd -P)/repo
(
  set -e
  export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
  git init --template= -b main "$repo"
  cd "$repo"
  git config core.hooksPath /dev/null
  git config user.name Example
  git config user.email example@example.invalid
  mkdir src
  printf 'RETRIES = 3\n' > src/limits.py
  printf 'calls = 1\n' > src/client.py
  git add src
  git commit -m Base
  git checkout -b topic
  printf 'calls = 1 + RETRIES\n' > src/client.py
  git commit -am Topic
  printf 'RETRIES = 2\n' > src/limits.py
)
"$review" examples/operator "$repo" --freeze examples/freeze/branch.json
```

Expect two required reviews. Check `snapshot.metadata` for the target, topic,
unique merge base, Git version, options and `merge-base-to-topic` rule.
Decode `snapshot.attachments["src/limits.py"].base64` locally. Three retries
allow four calls, even with two retries in the working file. Moving only
`main` to a new empty commit changes the comparison even for identical diffs.

### Operator scope

Use the existing CONFIG policy and catalog with a separate
[patch](../../examples/freeze/launch.json) or [branch](../../examples/freeze/branch.json)
SPEC. The following fields are required.

| Field | Operator decision |
| --- | --- |
| schema, version, change_id, label | Use 1, the scope revision, a stable change ID and a trusted label. Bump the revision when changing the scope. |
| mode, target, topic | For `patch` declare two revision IDs and supply exact bytes in `INPUT/change.patch`. For `branch` give two full `refs/heads/...` names in the authorized local repository INPUT. |
| expected | Nonempty list of [old, new] pairs. Repeat the path for edits, use JSON null for the absent side of an addition or deletion and include both rename paths. Every path needs a policy rule. |
| context | Required helper paths mapped to `supplied` under INPUT, or to `base` (merge base) or `head` (topic) in branch mode. An empty file has size 0, the SHA-256 of empty input and an empty base64 string, while a missing file leaves a gap. Use {} for none. |
| read_change, allow_read, transmit | Set true to authorize the entire change, list exactly the unique expected and context paths, and set transmission to false. Use the same simple path components as policy. |
| baselines | For each selected citation source, map its approved version ID from policy to the lowercase SHA-256 of `approved/ID.md` beside SPEC. The pin authorizes reading those bytes. Use {} for none. |
| max_bytes | Positive combined raw byte limit on the patch, attached files and approved documents. |

Supply a complete permitted change. The executable checks inventory and structure.
It cannot establish that the agent included every change in a supplied patch.
Retain the first result privately. Always recheck with `--resume` and its saved
comparison ID. Exit **0** returns a frozen or unchanged brief. Exit **1** gives
`stale`, the old ID and a fresh comparison ID without a handoff. Preserve the
prior result and freeze again without `--resume` for fresh checks and review.
Exit **2** reports a gap on stderr and withholds the brief. Resolve missing
or denied inputs with the operator, supply a complete text diff or narrow the
authorized comparison. Never trim a required file. A changed approved source
needs separate authorization and updated pins before a fresh comparison.

## Configure another product

Write a new `policy.json` in the product's operator directory. Use the same
trusted `catalog.json` there (a link to the pinned catalog works). Supply
the operator directory as the first argument and your separate brief as the
second. The shipped [policy](../../examples/operator/policy.json) and
[catalog](../../examples/operator/catalog.json) show the complete shapes.
Use simple IDs of 1–96 characters starting with a letter or digit and containing
only letters, digits, dot, underscore and hyphen. This applies to path components
too. Use positive JSON integers for all limits.

| Policy field | How to choose it |
| --- | --- |
| schema, release, version, catalog_version | Use 1, the loaded skill version, a product policy revision and the catalog's exact version. |
| repository, requirements | Unique product alias and approved requirement revision. |
| clarification | Empty list or unresolved question IDs such as `["does-first-call-count"]`. A question skips checks and requests a decision. |
| limits | Set rounds, requests, total tokens, USD cents and deadline seconds per change. Allow the mandatory jobs' combined maximum output. |
| sources | Map versioned IDs to approved values outside the candidate. Only references selected by rules belong to a job. |
| assignments | Give each an ID, version, [role](roles.json), named profile, mode and purpose. Every matching `review` is mandatory and uses `sync`. An `evaluation` can use `sync` or `batch` separately. |
| rules | Map each exact allowed path to artifact type, check ID, op, source ID and assignment IDs. Include at least one review per path. Use the same assignment ID for overlapping scopes. |

A [brief](../../examples/briefs/three.json) supplies one observed value per
changed path under `artifacts`. The operator chooses the operation.

| op | Approved source value | Brief observation |
| --- | --- | --- |
| at_most | Maximum positive integer | Positive integer including the initial call |
| same_items | Nonempty list of distinct allowed IDs | List of observed IDs in any order. Count, missing items and extras including duplicates are reported. |
| citation | Current reference ID | Object with boolean `section` and string `citation`. A structural pass still needs substantive assessment. |

## Model changes

The fixture adapter registers east (Sync, Batch, reasoning low/high) and west
(Sync, temperature 0–1). Both take 1–8192 maximum output tokens. Add a versioned
model alias in the operator catalog with a pinned ID, supported modes, settings,
price revision and enabled flag. Point one profile at that alias and revise its
version and settings. Bump catalog and policy versions and their matching pin.
Compare plans. Check destination, model ID, effective settings and unchanged
instructions. A model change cannot enable another protocol. Restore the
previous policy and catalog together to undo a switch.

## Upgrade and rollback

Keep separate trusted checkouts of the old and new commits and matching
operator bundles for each product. Run the same unlabelled brief on both pins.
Smoke.1 (Rust commit `5b654310aba4626ee7930c1e5a7223d08f4ca22d`) accepts it.
Smoke.2 requires a label and rejects it before opening
history. Update the product's checkout and policy release together. Bump the policy version. Recheck
`--plan` and the labelled control before using the same history. To roll back
one product, point just that product at its previous checkout and operator
bundle. Verify versions and rerun both products. Keep databases, outstanding
objections and holds intact. Stop on an incompatible history. Reconcile missing
evidence before resuming.
