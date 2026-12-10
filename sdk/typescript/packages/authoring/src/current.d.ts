/** @packageDocumentation Type declarations for `circular:current`, bound to a snapshot anchor. */

import type { CurrentEdgeHandle, CurrentActorHandle, PublicActorSpelling } from "@circular/core";
import type {
  CurrentAnnotationHandle,
  CurrentExportHandle,
  CurrentLookupNamespace,
  CurrentProjectModule,
  CurrentScopeHandle,
} from "./index.js";

/** The union of actor handle types for a named export generated from a snapshot. */
export type CurrentNamedActor = CurrentActorHandle<PublicActorSpelling>;

/** Looks up wires, scopes, exports, and annotations by exact key at this module's snapshot anchor. */
export declare const current: CurrentLookupNamespace;

/** Re-exports the generated current-actor handle family used by named actor exports. */
export type { CurrentActorHandle };

/** Re-exports the handle for disconnecting a current wire or replacing its options. */
export type { CurrentEdgeHandle };

/** Re-exports the union of public actor spellings used by generated actor exports. */
export type { PublicActorSpelling };

/** Re-exports the type of the snapshot's current lookup namespace. */
export type { CurrentLookupNamespace };

/** Re-exports the host record behind the fixed snapshot-specific lookup namespace. */
export type { CurrentProjectModule };

/** Re-exports the current scope handle with explicit removal only. */
export type { CurrentScopeHandle };

/** Re-exports the current export-mount handle with explicit removal only. */
export type { CurrentExportHandle };

/** Re-exports the current annotation handle with explicit removal only. */
export type { CurrentAnnotationHandle };
