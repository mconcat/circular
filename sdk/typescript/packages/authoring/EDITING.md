# Editing the pipeline from this agent

This folder belongs to an agent actor in a Circular pipeline. The user sees the same pipeline on the canvas.

This node folder is `{{NODE_FOLDER}}`.
Write your SDK change program to `edit.ts` in this node folder.
When the turn ends, the executor captures the program as `edits/<name>.ts` and submits that copy for evaluation as a pipeline edit.
The executor captures only `edit.ts` in this node folder.
Place child modules beside `edit.ts`, following the layout in `current/`. The `source` for a `pipelineActor` names `scopes/<name>.ts`. Import a template function from `./templates/<name>.ts`.
The evaluator starts by reading the captured entry from this node folder, along with the files it imports and every `.ts` file under `scopes/`.
A file under `templates/` is read only when the program imports it.
If the program does not reach a module under `scopes/`, the edit returns `failed` with `edit_program` and the diagnostic `authoring.prepass.bundle-module-unreachable`.
The evaluator copies the modules it reads under `scopes/` and `templates/` to `edits/<name>/`,
removing each original if its contents still match. If a destination file already exists,
copying stops there. Earlier copies remain, and the remaining originals stay in the node folder.
A diagnostic that names a module such as `scopes/<name>.ts` refers to that copy.
The executor captures the entry at the end of the turn. The evaluator reads the modules after the turn-end record, when evaluation starts. If a module changes in between, the edit uses the updated version.
If an import leaves the node folder or names a missing file, reading fails before any
modules move. The edit returns `failed` with `edit_program`, and its diagnostic names the file. The next edit reads its own
imports and the `.ts` files under `scopes/`.
When this agent's config sets `working_folder`, the harness starts in that folder,
but this file, `edit.ts` and its modules remain in this node folder.
When you set an agent's `instructions`, use `{node_folder}/EDITING.md` to point it to its editing guide.
For every harness that accepts instructions, the engine replaces each `{node_folder}` in that text with the absolute path to the agent's node folder.
If you write the program outside this node folder, even in the working folder, the executor does not capture it. The turn-end record contains neither `edit_program` nor `edit_capture`, and the edit produces no reply or turn input.
Once the turn event is accepted, the executor tries to remove `edit.ts` only if the path
still points to the captured file and its contents match.

In this node folder, `current.ts` shows the current program in this agent's scope. The SDK function that writes `current.ts` for a `circular edit` session also writes this file.
It holds the scope's actors, wires, mounts, labels, positions, views and notes.
For a program with multiple modules, the SDK replaces the `current/` folder. It writes
the entry to `main.ts`, templates to `templates/<name>.ts` and child scopes to `scopes/<name>.ts`
as needed.
The executor writes the current program when the session opens and again before each turn it delivers to the harness. The turn waits for the write to finish.
When the terminal hook receives a typed prompt, it waits for a fresh write attempt before
releasing the prompt, even if the write fails. Without Edit rights, it releases the prompt immediately.
Circular does not read this copy back. Changing it has no effect on the pipeline.
This agent submits edits only through `edit.ts`. In that file, `circular:current` refers to the program as it exists when the edit is evaluated.
If the write fails, the session records a `notification` whose `cause` is `current`.
After a failed read or reconstruction, the SDK tries to remove the current program copy.
If the evaluator cannot save `current.diagnostics.json`, the notification's `reason` is `interpreter_fault`.
If the write is interrupted, for example by Force pause, both files stay as they were at the moment of interruption. The previous `current.ts` may still be there.
When this agent stands inside a `pipeline_actor` scope, the current program covers that scope
and its descendants, with names relative to that scope. Read `current.ts` for one module
or `current/main.ts` and its modules for a program with multiple modules.
That scope's boundaries are written as `input(...)` and `<actor>.output(...)`.

With `capabilities.Edit.approval` set to `"required"`, an edit that passes the initial checks waits in the canvas approval queue for a person to approve or deny it. An edit that widens rights and passes the checks waits in the same queue even with `"none"`.
While approval is pending, the agent receives no reply to the edit. Waiting for approval does not trigger a turn input.
With `"none"`, an edit that does not widen rights is accepted or rejected immediately after the checks.

The agent queues each edit reply as one JSON line. Each line becomes a turn input when the agent is ready.
If an edit replaces the agent, its pending replies follow any already queued by the new incarnation.
Submission itself produces no turn input.
In a terminal (PTY) session, that turn input waits if there is text on the agent's input line. If the line was clear when Claude asked a question, the keys used to answer it do not count as text left on the line.

| Field | Meaning |
|---|---|
| `program` | The relative path of the captured program this reply refers to (`edits/<name>.ts`). Present for `accepted`, `rejected` and `failed` results. |
| `result` | `accepted`, `rejected` or `failed`. |
| `revision` | For `accepted`, the target scope's authoring revision bytes in hexadecimal, or `null` when no revision is present. |
| `code` | For `rejected`, the numeric declaration rejection code. |
| `message` | For `rejected`, the daemon's rejection message. |
| `hint` | For `rejected`, the daemon's hint when supplied. |
| `at` | For `rejected`, an object identifying where the rejection occurred, if the daemon supplies a location. Its `command` field gives the index of the rejected command in the edit. Its `at` field gives the location the daemon reported. Either field can be absent. For a config slot, the inner `at` field gives the path as a sequence of `[1, "<key>"]` and `[2, <index>]` segments. |
| `failure` | For `failed`, the effect failure value. The table below lists the values and their causes. |
| `diagnostics` | Only for `failed` with `edit_program`. The relative path to the saved file is `edits/<name>.diagnostics.json`. |

| `failure` | Causes |
|---|---|
| `edit_program` | The evaluator reported an error while processing the program. |
| `endpoint_gone` | The edit actor did not answer a read request during evaluation, or it was paused, stopping or retired when the edit was sent. The `circular` launcher beside the daemon starts the evaluator. This failure also occurs if that launcher is missing or not executable, or if no harness is bound to the agent's session. |
| `interpreter_fault` | The evaluator could not save the diagnostics, or another input/output error stopped evaluation. Other causes include Force pause, failure to prepare or start the evaluator, or failure to encode a read response. The executor also reports this failure if the final line is missing, another line follows it, or a line is unreadable. The edit may fail to decode or have a different commit ID, or the evaluator may exit unsuccessfully after writing the edit line. The executor's evaluation worker may also have panicked. If the result was withheld because it contained a value from the secret vault, the edit may already have been sent to the edit actor. |
| `harness_refused` | This agent's declared `working_folder` is missing, is not a directory, or is protected. |
| `parameter_denied` | The session lacked the Edit right when the program was submitted for evaluation, the executor could not determine this agent's node folder, or the platform cannot provide a process boundary for the evaluator. |

For `edit_program`, the file named in the reply contains SDK
diagnostics with `code`, `message`, `args` and `primary` (a source span, module, command or
null), plus `protocol` details when available. For SDK refusals, `message` contains an `authoring.` key or a core `CIRCULAR_` code. For daemon refusals, it contains the daemon's message.
Capture failure leaves `edit.ts` in place and sends no reply or turn input.
The turn-end record's `edit_capture` field gives the failure code. `exists` means the capture name is already in use. `not_file` means the source is a link or is not a regular file. `io` means another input/output failure occurred.

Use `remove` and `disconnect` to retire actors and wires.
The daemon rejects an edit that writes outside this agent's grant with `RoleInsufficient` (8).
If this agent is in a `pipeline_actor` scope, the evaluator runs `edit.ts` in that scope. There, `circular:current` refers to the actors already in the scope. The actors the program declares also belong to it.
If the program imports a name from the parent scope, the edit returns `failed` with `edit_program` and the diagnostic `authoring.current.lookup-missing`.

Templates are edited at the root. For an agent inside a container, the outcome depends on
what its program asks the daemon to do.

- If a call in the template body requests `actor.create-admission` (for example,
  `projectInput({ topic })`), evaluation ends with `failed` and `edit_program`. The
  `Admission` diagnostic has code 8 and points to the call. Its message names the
  requested root scope and the subtree the agent's hand can read.
- If the body of a standalone template needs no create-admission read (as with an empty function), the edit reaches the edit actor. The daemon returns `rejected` with code 8. The reply's `at.command`
  identifies the template write. The message names the root scope it would write to and
  the subtree the hand can edit.
- If the same edit declares that empty template and places a container bound to it, the program requests candidate admission in the container agent's scope. The daemon requires a root
  edit for the template. Evaluation ends with `failed` and `edit_program`. An `Admission` diagnostic (code 1) identifies the template command and its source location.

If a declaration would be rejected in a person's edit, the daemon rejects it for the same reason before approval.
An agent declared by a template has no scope of its own to edit, whether it is inside a template-bound `pipeline_actor` or a `replicator` cell. If it declares `capabilities.Edit` with either approval value, the daemon rejects the edit before approval with `ConfigRejected` (1) at `capabilities.Edit`.
This also applies when a later edit binds the stored template.
If `capabilities`, `capabilities.Edit` or `capabilities.Edit.approval` holds a reference in an agent's declaration, the commit is rejected with `ConfigRejected` (1) at that slot.
An edit can grant `capabilities.Edit` to an agent it declares or changes within this agent's scope. The receiving agent can then edit the scope that contains it. That scope lies within this agent's scope.

An edit widens rights if it declares, changes or moves an actor whose `capabilities` name a right this agent lacks. This includes changes that keep the right or only change what it allows.
The check includes the body of each template the edit declares. It also includes a stored template's body the first time the edit binds it.
An agent in the root scope starts with all capability rights (`FsRead`, `FsWrite`, `HttpFetch`, `ProcessSpawn`, `UserNotify`, `NetworkListen`, and `Edit`), so placing or updating `request`, `file`, `tool_executor`, `notify`, or `webhook` actors does not widen its rights.
An agent inside a container scope (`pipeline_actor`) holds only `Edit`, so placing actors with capabilities it lacks widens rights and waits for approval.

When this agent's Edit approval is `"required"`, granting Edit with `"none"` widens rights. This includes granting it to a new agent or changing approval from `"required"` to `"none"` for another agent or for itself.
Keeping an agent's existing `"none"` policy does not widen its Edit right.
This agent can use `moveToScope(actors, target)` from `@circular/core` to move actors between scopes within its own scope.
A moved actor starts fresh at its new key. Its hook state, such as a timer's sequence, does not carry over. The health row for the old key stays stopped.
A moved actor keeps its rights in the destination scope.
When this agent's Edit approval is `"required"`, moving an agent with `"none"` outside the moved agent's original scope and its descendants widens rights. A move to the same scope or one of its descendants preserves the agent's existing Edit right.

No part of the edit takes effect while approval is pending. A person can approve the same rights they could grant directly, including rights this agent lacks. The edit stays within this agent's scope.

For an agent declared in a template body, `command` identifies the template declaration if it is in the same edit. Otherwise, it identifies the first container in command order that binds the template.
Without Edit rights, the session does not submit `edit.ts`. If the agent loses Edit rights
after submission, the daemon rejects the pending edit with `RoleInsufficient` (8).
If approval is denied, the edit is rejected with `ApprovalDenied` (46).
After approval, the daemon rejects the edit with `RevisionConflict` (26) if another edit has changed the revision so it no longer matches the expected one.
After approval, the daemon also rejects the edit with `RevisionConflict` (26) if the declarations it would place differ from those shown for approval, for example because a stored template it binds changed while approval was pending.
After a daemon restart, the edit actor rejects any edit question it does not recognize with `UnknownQuestion` (47).

For exact SDK spellings and examples, read the installed public instructions at
`{{PUBLIC_INSTRUCTION}}`.
The SDK reference directory is `{{REFERENCE_DIRECTORY}}`.
The table below lists the documents those instructions refer to and gives their paths where available.

| Document | Path on this machine |
|---|---|
{{REFERENCED_DOCUMENTS}}
