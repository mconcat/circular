/** @packageDocumentation Typed descriptors for observations. Each feature registers its own observation names. */

import type {
  CircularValue,
  DeliveryDiscipline,
  Generation,
  Incarnation,
  NonNegativeInteger,
  QueryDescriptor,
  Stamp,
  SubscriptionDescriptor,
  TargetName,
} from "@circular/protocol";

/** The two families of observation values. */
export type ObservationFamily = "Occurrence" | "Fact";

/** A registered observation kind together with its canonical first-order arguments. */
export interface ObservationKindKey<Args = CircularValue> {
  /** The registered flat observation target name. */
  readonly name: TargetName;
  /** Canonical arguments interpreted only by the owning observation registration. */
  readonly args: Args;
}

/** An immutable typed occurrence emitted at a logical stamp by one runtime incarnation. */
export interface Occurrence<Kind> {
  /** The occurrence-family discriminant. */
  readonly family: "Occurrence";
  /** Stamp inherited from the fact that caused this occurrence. */
  readonly at: Stamp;
  /** Runtime incarnation that emitted the occurrence. */
  readonly by: Incarnation;
  /** Registration-owned typed occurrence payload. */
  readonly kind: Kind;
}

/** A complete conflation key for a registered fact domain. */
export interface FactKey<Subject> {
  /** The registered flat fact-domain name. */
  readonly name: TargetName;
  /** The registration-owned complete fact subject. */
  readonly subject: Subject;
}

/** A typed transition that replaces the current fact value for its key. */
export interface Fact<Subject, Value> {
  /** The fact-family discriminant. */
  readonly family: "Fact";
  /** Complete key used as the subscription conflation slot. */
  readonly key: FactKey<Subject>;
  /** Registration-owned current fact value. */
  readonly value: Value;
  /** Incarnation or registry generation that owns this transition lineage. */
  readonly generation: Generation;
  /** A monotonic sequence for this key and generation. */
  readonly sequence: NonNegativeInteger;
}

/** The complete observation value union used by generic tooling. */
export type ObservationValue<OccurrenceKind, FactSubject, FactValue> =
  | Occurrence<OccurrenceKind>
  | Fact<FactSubject, FactValue>;

/** An occurrence target descriptor whose loss behavior is derived from registered density. */
export type OccurrenceSubscriptionDescriptor<
  Args,
  Kind,
  Anchor,
  Discipline extends Extract<DeliveryDiscipline, "lossless" | "credit">,
> = SubscriptionDescriptor<Args, Occurrence<Kind>, Anchor, Discipline>;

/** A fact target descriptor, always conflated by its complete fact key. */
export type FactSubscriptionDescriptor<Args, Subject, Value, Anchor> = SubscriptionDescriptor<
  Args,
  Fact<Subject, Value>,
  Anchor,
  "conflated"
>;

/** An observation scan descriptor defined by a feature. The client keeps no list of scan kinds. */
export type ObservationQueryDescriptor<Args, Item, Anchor, Paging extends "none" | "cursor"> = QueryDescriptor<
  Args,
  Item,
  Anchor,
  Paging
>;

/** An observation registration that a feature exposes to general-purpose GUI tools. */
export interface ObservationDescriptor<Args, Payload, Anchor, Discipline extends DeliveryDiscipline> {
  /** Whether the payload carries an immutable occurrence or a fact that replaces its previous value. */
  readonly family: ObservationFamily;
  /** The feature-owned subscription descriptor containing the actual flat target name. */
  readonly subscription: SubscriptionDescriptor<Args, Payload, Anchor, Discipline>;
}
