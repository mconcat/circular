# `@circular/client`

Use this client to work with an established session. `establish` exchanges `Hello` and `HelloAck`, starts a single receive loop that uses correlation keys to route incoming envelopes, and returns an `OwnerLocalSession`. The Hello names its
target, and the session keeps it: `hello.target` is `{ kind: "Daemon" }` or `{ kind: "Pipeline", project }`,
where `project` is a pipeline's 32-byte ProjectId. The daemon rejects a Hello that omits its target, even if a pipeline is available. `established.target` identifies the target selected by the daemon. The daemon listens on its socket before its pipelines finish opening. If a Hello names a pipeline that is still opening, the daemon replies once it opens. Use `pipeline.roots` to see which pipelines are still opening.

A `DaemonSession` can query `pipeline.roots` (`pipelineRoots`), `daemon.health` (`daemonHealth`, including the active defaults), `daemon.harnesses` (`daemonHarnesses`), `agent.harness-candidates` and `agent.terminals`. Use `agentTerminals` with null arguments and decode its reply with `agentTerminalsPageFromValue` to read the saved terminal bindings. `pipeline.roots` returns one `{project, site, name, lifecycle, pause, execution, unstood, failure, failure_detail}` row per pipeline, also available through the credit subscription `pipelineRootsSubscription`. The session can send `SetAgentHarness` (`setAgentHarness`), `SetAgentTerminal` (`setAgentTerminal`), and `CreatePipeline` (`createPipeline`). Each `pipeline.roots` row has either a `project` or a `site`. `unstood` lists actors in the applied revision that System reports are currently absent, including actors that failed to start. An empty list means it reported none, and null means it supplied no list. The `site` field gives the directory when the daemon is still reading the pipeline identity (`execution` is `opening`) or could not read it (`failure` gives the reason). `name` is the
pipeline's last recorded name, or `null`; names need not be unique, and a `site` row has none. A row's
`pause` is `{ force }` after an accepted Pause (`false`) or Force Pause (`true`) and `null` after Resume or
while nothing is paused. The same System fold supplies `lifecycle` and `pause`. The latter has the same shape as `anchor.pause` in `pipeline.health` and is `null` when `lifecycle` is `null`. For a failed or retired pipeline, the row reflects the fold at the time execution failed. A row's
`execution` is `opening`, `standing`, `failed`, `retiring` or `retired`; a created pipeline stands from
its creation, before its first edit. A site's row changes
when it finishes opening, and a retired pipeline's row is `retiring` until its execution is reclaimed
and `retired` after, with failure 38 `pipeline.retired` when that reclamation was clean. A `PipelineSession` targets one pipeline. Use `exchange` to send any verb and receive its reply envelope, and `authoringSnapshot` to read authored state. To read accepted edits, call `openSubscription` on `authoringCommits` with `authoringCommitArgumentsValue(scope, anchor)` from `@circular/protocol/authoring-query`. In the snapshot’s `anchor`, `project` identifies the pipeline that owns the `cursor`. A session for another pipeline rejects the subscription with code 42. Use `interactions.inject` to inject into an export mount and `replay` to open replay lenses. The functions
below (`edit`, `waitForAdoption`, the pipeline's query readers) take that session.

For owner-local authoring, name the pipeline and request the session roles explicitly:

```js
const session = await establish(transport, {
  resourceCeilings,
  hello: { target: { kind: "Pipeline", project }, requestedRoles: [1n, 4n, [2n, []]] },
});
```

The sequence is Reader, Operator, and root Writer in canonical Value byte order. Omitting
`hello.requestedRoles` sends `[]`; it does not request authoring authority. A refused Hello throws
`SessionError` with `code === "ESTABLISHMENT_REJECTED"`. Its message displays the daemon's code,
message, and optional hint, and its standard `cause` retains the original rejection object without
adding absent fields.

After establishment, ordinary command rejection remains a `Rejected` result value. Query pages retain their anchors and explicit
terminal markers. Subscription handles retain the server-selected delivery discipline; only credit-based
handles can grant credit.

`edit(session, { scope, commitId, expectedRevision, expectedEnvironment, commands }, { openSession })`
sends one edit of the authored state under `scope` (its segment list from the root) as one `Edit` message
and returns the daemon's answer as a value: `accepted` with the commit metadata, or the daemon's
`Rejected`. In a rejection, `authoringEditAdmission` reports the location in `diagnostics[].at` as `{command?, at?}`. `command` is the rejected command's index in `commands`, and `at` is the location reported by the daemon. With
neither, `at` is `null`. Without `expectedRevision` the edit carries no precondition.

If the reply is lost, `edit` resends the same body once with the same `commitId`. After a request timeout it uses the same session. If the session ended or its transport failed, it uses the session returned by `openSession()`. The daemon answers a `commitId` it has already committed with that
commit's first answer, before it applies the commands or compares the revision.
Resending a rejected edit with the same body and `commitId` returns the same rejection.
Reusing a `commitId` with different content is rejected with code 43 (`IdempotencyConflict`). The result is `unknown` if the retry gets no readable reply. Its reply may also be lost, the client may reject it before sending, or there may be no session because `openSession` was omitted or returned none. The
answer is also `unknown`, and the edit is not sent again, when an answer arrives that is not the Edit's
`CommandResult`. An `unknown` result means the edit may have committed or been rejected. The diagnostic describes the send attempts and gives the `commitId` to look up in the authoring-commits feed. `edit` neither
opens nor closes the session it is given; a session `openSession` opened belongs to the caller that
supplied it. A malformed request, or a value the codec or the slot pool refuses, throws before anything
is sent.

Before injecting into the edited graph, call `waitForAdoption(session, result.value.metadata)` with the accepted edit result.
The authoring host returns the same metadata as `result.commit`.
The wait reads the first recorded outcome at or after the commit's revision, even after a later Resume.
A `failed` result carries the failure code. The wait does not retry.
The authoring host sends each program through `edit`.

`session.replay.start({ from, pace })` opens an observational lens. The accepted result's
`value` is the lens handle. `lens.rewind({ to, pace })` moves backward or forward;
`lens.rewind({ pace })` changes pace at its current position. `lens.end()` closes it.
Use the `target` returned by `timeline.at` for `from` and `to`.
There are no separate seek, pace, or operation-cancellation methods.

Read open requests with `runtimeApprovals` on the pipeline session. Each row includes `approval_path`, the path to the setting in the emitter’s config that queued the request, or null. Choose a row and pass its `item` and `project` to `decideApproval` with `Approve` or `Deny`.

```js
import { OWNER_LOCAL_SOCKET_NAME, OWNER_LOCAL_RESOURCE_CEILINGS,
  runtimeApprovals, runtimeApprovalsPageFromValue, decideApproval } from '@circular/client';

const rows = [];
const stream = session.hold(runtimeApprovals.name);
try {
  const page = { limit: 100n };
  for (;;) {
    await stream.send('Query', 'Query', { name: runtimeApprovals.name, args: null, page });
    const reply = await stream.next();
    if (reply?.kind?.verb !== 'QueryResult') throw new Error('Expected QueryResult');
    const [tag, body] = reply.payload;
    if (tag !== 1n) throw new Error(body.message, { cause: body });
    const { items, terminal } = runtimeApprovalsPageFromValue(body);
    rows.push(...items);
    if (terminal === 2n) break;
    if (terminal[0] === 3n) throw new Error('Approval query ended with a diagnostic', { cause: terminal[1] });
    page.cursor = terminal[1];
  }
} finally {
  stream.release();
}

// The caller chooses selectedIndex from the complete list.
const row = rows[selectedIndex];
if (row) await decideApproval(session, { item: row.item, project: row.project, decision: 'Approve' });
```

The constants are also exported by `@circular/client/owner-local`. They mirror
`circular_transport::OWNER_LOCAL_SOCKET_NAME` and `circular_core::Ceilings::for_boundary(Boundary::Wire)`.
A caller passes the ceilings explicitly to `establish`; they are fixed wire limits.

`pipelineHealthPageFromValue`, `recordsPageFromValue`,
`actorEventsPageFromValue`, and `runtimeApprovalsPageFromValue` read the successful
query page body of a pipeline's queries; `daemonHealthPageFromValue`,
`pipelineRootsPageFromValue` and `daemonHarnessesPageFromValue` read the daemon's. They preserve UInt carriers, cursors, terminal arms, cuts (each with
the project of the pipeline it was read in), and opaque record bytes. Fetch each timeline page yourself. The reader neither collects pages nor infers histogram bins. A missing actor in `pipeline.health` has no
published health row: absence does not establish that the actor is alive or dead.
Every `actor_emission` item carries its producer's recorded `result`: `[UInt(1)]`
for Ok, or `[UInt(2), reason]` for Err, using the same reason object as inlet
preprocessing. A missing result is rejected. The body's fields do not determine
success. The producer's `at` stamp identifies each emission; `index` names the
arrival that caused it, so several emissions can share that index.
`pipelineHealthPageFromValue` interprets each actor's last recorded state using the anchor's `lifecycle`. A boot or restart that leaves no pipeline standing records no actor state. When
the word says no pipeline stands (`activation_failed`, `recovery_failed`, or `null` before any
stream opened), every row's `state` is `not_standing` and its recorded state is in `recorded`.
Pausing does not change whether a pipeline stands; `anchor.pause` is null or `{ force: boolean }` and does not change how rows are read.
Use the row's `project` when you send the decision. A session for a different pipeline refuses it with code 42.
`decideApproval` returns the existing accepted/rejected TransitionResult arms;
transport failures and malformed or mismatched receipts throw. `Deny` uses the same
function and existing daemon verb.

`actorEventParents(row, rows)` matches an `actor.events` row's recorded `causal_parents` against the rows you supply. It fetches no additional rows. For each parent, the result is `found` with its row, `absent` with `not_in_rows`, or `undecidable` with a reason. `emission_arrived_twice` means the sending actor recorded two arrivals of one emission. `no_sending_end` means a row names an emission but did not arrive over a wire. `stamp_shared` means a supplied row has the stamp in `at` and another supplied row carries it, or a supplied row carries the parent stamp of a `_lifecycle` row. That parent is a record without an event row. Two events share the stamp. Currently only an emission and its sender's next arrival can share one. A row without `causal_parents` gives an `unknown` result.

`agentHarnessCandidatesPageFromValue` reads one `{name, found, transports, config_keys, settings, login}`
row per declared harness from `agent.harness-candidates`. To find a program, the daemon checks
the declared candidates first, then their filenames in the absolute directories of the saved
harness path. `found` is the first path a bind would accept, or `null`. `login` describes that
program under the adapter’s default settings. `transports` lists the accepted transports.
`config_keys` lists the harness-specific agent config keys this declaration accepts.
The daemon uses the same check at commit. `settings` lists choice settings as `{name, default, choices: [{value, path}]}`, with a resolved
path or `null` per choice. To bind a program, use `setAgentHarness`.

The three harness queries, `agent.harness-candidates`, `daemon.harnesses` and `agent.harnesses`,
take `null` or `{login: {budget_ms}}` as args (`HarnessLoginRead`), where `budget_ms` is a
positive UInt. With `null` the daemon reads the lists and runs no check: every login row has
status `unknown` and reason `not_checked`. With `{login: {budget_ms}}`, the daemon runs each adapter's declared sign-in check using that harness program, in the same environment and OS boundary as a turn. If a check is still running `budget_ms` milliseconds after the request, the daemon stops it and reports `deadline_exceeded`. The check can write the harness's own files in its
login home. The daemon creates no home for it; a missing home reads `home_unavailable`. The daemon replies after the checks finish. If you set `requestTimeoutMs`, allow more time than `budget_ms`. A login row (`HarnessLoginItem`) is `{account, home, status, reason, sign_in}`,
one per login home, and one per account with an account pool. `account` is the pool account's ID or `null`. `home` is the resolved absolute home or `null`. `reason` is one of
`HarnessLoginReason` (`@circular/protocol/tables`), and `status` follows from it: `confirmed` is
`logged_in`, `authentication_required` is `not_logged_in`, and every other reason is
`unknown`. A refusal with code 41 (`QueryUnanswered`) means the daemon's work for the check
produced no answer.

`sign_in` contains the shell command for the row’s program and authentication home, or `null`
when unavailable. `setAgentHarness(session, { harnessPath: { budgetMs } })` reads the login
shell’s `PATH` and saves it for the state directory. Read the saved string or `null` from
`daemon.harnesses` at `anchor.harness_path`.

`createPipeline(daemonSession)` sends the `CreatePipeline` command and creates one top-level pipeline
in this daemon. It needs the Operator role. On success, `[1n, {project, at}]` identifies the new pipeline by its ProjectId and gives the commit of its creation record. A refusal `[2n, {code, message}]` (39) means
nothing was recorded, so sending again is safe. Code 40 comes back as `{status: 'unknown', code, site,
message}`: the creation's outcome is unknown and the pipeline may exist. Before sending again, find
`site` in `pipeline.roots` (the row whose `project` as hex, or whose `site`, is that value). A thrown
error after the send means the answer was lost or not readable, and the pipeline may exist too:
compare the list read before the call with the list now.

`renamePipeline(pipelineSession, name)` sends `RenamePipeline` and records the new name for the session's pipeline. Passing `null` clears the name. `retirePipeline(pipelineSession)` sends `RetirePipeline`. The retired pipeline's journal remains readable. The pipeline cannot run again, and there is no command to restore it.
Both need the pipeline's root Writer (`[2n, []]`). In an accepted answer `[1n, {at}]`, `at` is the
position at which the pipeline's edit actor recorded the request. A refusal `[2n, {code, message}]` is a result: 38 for a retired or unavailable
pipeline, 8 for a session without the root Writer. After a retirement every command on that pipeline
is refused with 38 `pipeline.retired`, or with the failure's own code (23, or 38 `system.stopped`) when
its execution was not reclaimed cleanly. A session opened on it afterwards holds the Reader role only
(its `established` roles say so); queries and record subscriptions still read its records. A thrown error after the send
means the answer was lost: read `pipeline.roots` before sending again.

`setAgentHarness(daemonSession, { name, program })` sends the `SetAgentHarness` command: the
daemon checks the name and the executable, rewrites that name's entry in its settings
document (`config.toml` `[agent] harnesses`), and hands the binding to each of its pipelines,
where an agent that declares the name takes the new executor between turns. Acceptance means
the binding was saved. `changed` reports whether the command changed this name's binding row in
`[agent]`. `program: null` erases the entry. Nothing is recorded in the journal. A
refusal (6401, 6402, 6403, or 6404–6411 for an invalid or unavailable account pool) is returned
as a result arm. `daemonHarnessesPageFromValue` reads one `{name, saved, saved_settings, saved_pool, saved_login}` row per saved binding from `daemon.harnesses`. `saved_login` contains that binding's login rows.
`authoringActorAccess` names the `authoring.actor-access` query, and `authoringActorAccessPageFromValue` reads its absolute actor addresses and named capability requirements.

`agentHarnessesPageFromValue` reads one row per name from a pipeline's `agent.harnesses` page. `program`, `settings` and `pool` show the binding the pipeline held when the daemon answered. `saved`, `saved_settings` and `saved_pool` come from the settings document. `application` reports how that pipeline handled the last saved request it received (`pending`, `applied`, `failed` or `unavailable`). `login` contains the login rows for the binding held by the pipeline. `saved_login` contains them for the saved binding. Each field is `null` if its binding is absent.
A `failed` application with a `null` `detail`
has as its `reason` the code `setAgentHarness` returns when it refuses that binding. When that
pipeline's System did not receive the binding, the `failed` application's `reason` is
`PipelineUnavailable` (38) and its `detail.code` is `system.stopped`. `program` and `saved` can each be
`null`; a row with both `null` carries only the application of an unbind. `application.request` identifies the saved request by its `program` (`null` for an unbind), `settings`, `pool` (`null` without a pool), and the `correlation` of the envelope that carried it. It is `null` for
the binding the pipeline read when it opened. `setAgentHarness` is accepted before a pipeline
observes the request, so a page read just after it can still show an earlier request's
application. Read `application` as that save's outcome only when `request.program`,
`request.settings` and `request.pool` equal `saved`, `saved_settings` and `saved_pool`.
An application whose `request` is `null` is the outcome of the binding the pipeline read when it
opened; until the pipeline receives a later save, that binding can be the earlier one.

An account pool supplies `pool: { accounts: [{ id, home }], policy? }` in that request.
Each account’s `home` is the directory the harness uses for that account.
Saving the binding does not check the login. To check each account's home, run the harness queries with `{login: {budget_ms}}`.
`setAgentHarness` throws a `TypeError` without sending when `pool` comes with `program: null`.
It also throws when `pool` is not an object with an `accounts` array, an optional `policy` and no
other keys, when a given `policy` is neither `on_limit` nor `round_robin`, or when an account is
not an object with exactly a non-empty string `id` and a string `home` that starts with `/`.
The daemon first checks the name, the program and the settings as it does for any binding.
Next, a harness whose adapter declares no `[session]` table is refused with
`account_pool_unsupported`.
The daemon then resolves the settings and the session binding as it does without a pool.
The daemon then checks the pool in the order shown below. It rejects the binding at the first failed check.
The daemon makes these checks before it saves the binding, except the checks against the node
folders in steps 3 and 4 and the creation in step 7.
When the settings select the harness's `circular` home, that home is the shared home.
After these checks and before it saves the binding, the daemon creates it with mode 0700 if it
is missing, as it does for any binding that selects a `circular` home.
If it cannot, it saves nothing and refuses with code 2.
The shared session directories and the session links of step 7 are still created by the
pipeline.
Each pipeline repeats all the checks and setup steps with its own node folders when it applies the binding.
A refusal there is that pipeline's `failed` application, with the same reason.

A path is inside a place when it is that place or lies under it.
A strict child is any path inside a directory except the directory itself.
A real path is a path with its links resolved.
A missing place has the real path of its nearest existing ancestor followed by the rest of its
name.
A written path is the path as given, before its links are resolved.
The shared home is the path of the setting that the adapter's `[accounts] setting` names.
The session directories are the adapter's `[accounts] session_directories`.
The session files are the adapter's `[accounts] session_files`.
A session directory holds every path inside it.
A session file covers its own path and paths formed by appending `.`, `-` or `_` followed by any suffix.
The authored paths are the harness's write-denied paths that the adapter declares under the
account home setting, such as `{settings.home}/agents`.
The secret paths are the paths that the daemon's host adapter lists as secret, such as `~/.ssh`
and `~/Library/Keychains`.

1. An empty `accounts` list is refused with `empty_account_pool`.
   Then, account by account, an `id` that contains a control character is refused with
   `invalid_account_id`.
   A `home` that has a `..` component or names the root directory is refused with
   `invalid_account_home`.
   An `id` that an earlier account already used is refused with `duplicate_account`.
2. A harness whose adapter has no `[accounts]` table is refused with
   `account_pool_unsupported`.
   A harness whose settings have no path setting by that name is refused with
   `account_home_setting_missing`.
3. Account by account, a `home` whose real path cannot be resolved or is not an existing
   directory is refused with `account_home_unavailable`.
   Then a shared home whose real path cannot be resolved, such as a dangling link, is refused
   the same way.
   If the real path of the pipeline's node folders cannot be resolved, the check returns `invalid_account_home`.
4. Account by account, a real home that is inside the real node folders, or has them inside it,
   is refused with `invalid_account_home`.
   So is a real home that is not the real shared home but is inside it or has it inside it.
   A real home that is inside an earlier account's real home, or has it inside it, is refused
   with `duplicate_account`.
5. Account by account, the shared home is refused with `account_home_unavailable` unless its
   real path is a directory, or is missing and its nearest existing ancestor is a directory.
   Then each session directory is checked in turn, and then each session file.
   A session directory in the shared home is refused with `account_session_path_conflict`
   unless it meets the same condition.
   A session file in the shared home is refused with `account_session_path_conflict` unless its
   real path can be resolved and is a file or missing, so a dangling link there is refused.
   If the account and shared homes have different real paths, the corresponding entry in the account home must be missing or link to the same real path as the entry in the shared home.
   Anything else there is refused with `account_session_path_conflict`, including the
   account's own session directory or file that a home used for ordinary logins usually has.
   An entry there that cannot be read is refused with `account_home_unavailable`.
6. Account by account, the daemon resolves the turn boundary as if that account were selected,
   with its `home` in place of the account home setting.
   A shared session directory or file whose path is not a UTF-8 absolute path without `..`
   components is refused first, with `account_session_path_conflict`.
   The same requirement applies to the path in the shared home that corresponds to an authored path. Violations also return `account_session_path_conflict`.
   Next, the daemon resolves the secret paths, the other accounts' homes, the state directory, and the harness's write, write-denied and login paths, in that order.
   The selected account's `home` is among the write paths when the harness's write paths name
   the account home setting.
   If any of those paths cannot be resolved, the check returns `invalid_account_home`.
   The same error applies to any path other than the state directory if its written path is inside that directory but its real path is not a strict child of the directory's real path.
   Next, a shared home whose real path cannot be resolved is refused with
   `account_session_path_conflict`.
   A shared session directory or file also triggers `account_session_path_conflict` if its path cannot be resolved or violates the same state directory rule.
   Each shared session directory or file must be a strict child of the shared home after links are resolved. Otherwise the check returns `account_session_path_conflict`.
   The same error applies if a shared session directory or file holds the real path of the state directory, a secret path, or another account's home.
   The same error also applies if the real path of a shared session directory or file is inside the real path of the state directory, a secret path, or another account's home, unless the shared home's real path is also inside that same location.
   A shared session directory or file inside a real secret path also triggers `account_session_path_conflict`, unless the state directory's real path is inside that secret path and the directory or file is a strict child of the state directory's real path.
   Next, when the real shared home is inside another account's real home, each authored path is
   checked in turn.
   One whose path of the same name in the shared home cannot be resolved or breaks the same
   state rule is refused with `account_session_path_conflict`.
   When its real path is the real path of the same name in the shared home, two paths are then
   judged in turn: that real path, and the path of the same name in the shared home with only
   its parent's links resolved.
   Each one inside another account's real home is judged by the rules above for a real shared
   session directory and refused the same way.
   Each path that passes these checks is read-only during the selected account's turns.
   Then an account whose real home is inside the real state or a real secret path is refused
   with `invalid_account_home`, unless that home is inside one of the harness's real write paths
   that is a strict child of the real state.
   So is an account whose harness write paths, login paths or bound `program` have a real path
   inside another account's real home.
   A program whose real path cannot be resolved is not refused for this reason.
7. After every account passes, the pipeline goes account by account and creates the missing
   shared directories, then the missing session links.
   It does not create session files.
   A directory that cannot be created is refused with `account_home_unavailable`.
   A link that cannot be created is refused with `account_session_path_conflict`, unless its
   place already holds a link whose target has the same real path as the one in the shared home.

Omitting `policy` selects `on_limit`; an explicit `round_robin` keeps that policy.
The SDK sends an omitted policy unchanged for the daemon to resolve.
The same default applies to pool tables in `[agent] harnesses`.
The daemon writes the resolved policy into saved pool tables, into the `pool` and
`saved_pool` objects returned by `agent.harnesses`, and into the `saved_pool` objects returned
by `daemon.harnesses`.

`edgeDepths` is the `edge.depths` credit subscription (Null args, opened through
`openSubscription`). Opening it asks every standing actor once, and each frame carries one row as
an actor answers, so a fast actor's rows arrive while a slow one is still in its turn. Each `{edge, depth, queued, capacity}` row describes one wire into an actor that answered. The receiving actor measures the wire at its inlet. `edge` identifies the wire in the same format used by `actor.events` rows.
`depth` counts inputs received on the wire that have not been recorded as arrivals. They are held at the inlet or waiting to be recorded. An actor-health transition reports the same measure in `mailbox_depths`. `queued` counts recorded arrivals on the wire that have not been consumed. `capacity` is the wire's limit,
expressed as an integer. A wire with no declared capacity has a limit of 64, independent of the other wires entering
the same actor. If an actor ends before answering, the stream includes one `{actor, code}` row with the daemon's `EndedBeforeAnswering` code. The stream ends with reason `Complete` once every actor queried has answered or ended. If an actor never answers, it produces no row and the stream stays open until the client closes it. Check the actor's health row for the reason.
`edgeDepthsItemFromValue` reads one frame payload. The frame reports current depths. It is not recorded. For a past cut, depths are available only where an actor-health transition recorded them.

A stale authoring revision is refused with `RevisionConflict=26`. Read the returned
`diagnostics` for its code, message, and optional hint; the result's `reason` alone does
not identify the daemon's rejection. Take a fresh complete snapshot before preparing the
next change. The client does not expose an undo/redo method across edits.
