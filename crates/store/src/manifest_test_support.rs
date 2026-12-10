//! Explicit fixture creation fact; never used by production issuance.
pub fn creation() -> crate::ProductCreation {
    crate::Creation {
        project: [0x10; 32],
        environment: circular_protocol::declaration_payload::AuthoringEnvironment {
            declaration_schema: vec![0xa1],
            spec_set: vec![0xa2],
        },
    }
}

pub fn manifest(
    run: crate::StreamId,
    creation: crate::ProductCreation,
) -> crate::RunManifest<crate::ProductStore> {
    use crate::*;
    use circular_core::{
        EncodedPayload, NonZeroTicks, PayloadVersionTag, TicksPerSecond, TimeSourceKind,
        TimeSourcePlan,
    };
    let payload = || EncodedPayload::new(PayloadVersionTag::FIRST, &[]);
    RunManifest::new(
        run,
        ManifestGroups::new(
            TimeParams::new(
                TicksPerSecond::new(1000).unwrap(),
                NonZeroTicks::new(1).unwrap(),
                payload(),
                TimeSourcePlan::Single(TimeSourceKind::Manual),
                OpaqueId::new(0),
            ),
            PlacementParams::from_validated(payload()),
            FailureParams::from_validated(payload()),
            payload(),
            RevisionContext::try_new(creation, vec![]).unwrap(),
            RunInputs::from_primary_data(payload()),
        ),
    )
}
