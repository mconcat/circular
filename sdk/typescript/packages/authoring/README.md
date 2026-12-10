# `@circular/authoring`

This package defines how a client prepares a Circular program and how the host executes it.

Use the root entry point to run the semantic prepass, submit a program as one edit, read a complete snapshot of authored state, and resolve the virtual module for the current state. A complete snapshot is an anchor plus
the protocol's compacted list of existing `DeclarationCommand` values. Each client folds those commands
directly into the read model it needs. `generateProgram` from `@circular/generator` reconstructs the root SDK module and any modules for child scopes and stored templates from the compacted declarations.

Import an existing actor by its exported name from `circular:current` in the scope you are editing. The same module exports `current` for looking up actors, wires, scopes, exports and annotations by key. The host builds the lookups from the complete snapshot and the identity binder for its anchor. Reading a handle property uses that local lookup.

Only the outer host calls `CodeExecutionHost.execute`. Synchronous SDK calls
add exact existing `DeclarationContentCommand` values to the program's command list while the module
evaluates. The host queries the daemon for admission, including the ports a configuration supplies. For an approved program, the host submits the resulting list as one edit through `edit(session, request)` from `@circular/client`. For a dry run, it sends the list to `authoring.edit-admission`. A module that throws submits no edit.
The returned `commands` contain the same values the SDK added during evaluation. Returning them neither applies a second mutation nor converts them to a graph IR.

The ES modules run without a build step and include the pinned TypeScript semantic prepass. The `current` namespace provides five lookups. During evaluation the handle rejects unknown members. The prepass rejects iteration over the namespace and use of the namespace as a value. Reading newer state means taking a complete snapshot again.


Use [`@circular/generator`](../generator/README.md) to reconstruct a program. It has no TypeScript dependency.
The source bundle, diagnostic, and generated-result types are imported from that package.
