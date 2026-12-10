# `@circular/generator`

Prints compacted declaration commands as ordinary SDK source without a TypeScript dependency.
The journal holds the original declarations. Use the generated source to inspect the declarations. In an edit session, write changes in a separate SDK program.

```js
import { generateProgram, generatorEnvironment } from '@circular/generator';

const result = generateProgram(commands, { ...generatorEnvironment, specSet, catalog, admissions, templateAdmissions });
```

The result is complete source or structured rejection diagnostics. The package owns
`ProgramGeneratorOptions`, `GeneratedStructure`, `SourceProgramBundle`, and their shared
source and diagnostic types. Use `@circular/authoring` to prepare and execute source.


`generateProgram(commands, { bindings, sdkVersion, specSet, catalog, admissions, templateAdmissions })` reconstructs a flat program as one module. For a pipeline with child scopes or stored templates it produces a source bundle. Catalog rows describe static ports. Placed actors take their admission rows from
`admissions`, keyed by binding path. Each stored template takes its own relative rows from
`templateAdmissions`, the port query's `templates` map. The generator prints the port label if present. Otherwise it prints the port ID. An endpoint without a matching row or a template with
missing or rejected admissions produces a diagnostic.
The generator writes the root scope to `main.ts` and recursively writes child scopes to `scopes/<name>.ts`. The installed host validates the whole bundle and merges parent topic name lists with child project boundaries. Template scopes use `templates/<name>.ts` with one project input and zero or more project outputs. `replicator` carries exactly `at`, `ttl`, and `capacity`; the installed host tries create-admission and records any container rejection before using the catalog path with the validated policy. This implements authoring round trips; cell execution remains outside this host.
The root entry exports `generateProgram` and `generatorEnvironment`; the latter supplies the installed SDK version and constructor bindings.

Reconstruction preserves mounts at their authored scope and resolves descendant endpoints relative
to that module. The generator prints zero dimensions in `size` and `board`, and includes `view.config` in
the generated source. The SDK checks reserved fields when that source runs. For example,
a numeric `heading` is rejected. The engine accepts a view with a text heading and refuses
a board with zero width or height. An export with `operations` needs a surface, even when
`operations` is explicitly null. The generator cannot reconstruct unknown commands, raw moves, or combinator actor declarations from compacted state. It prints preprocessing steps on the wire.
