//! Version-1 core Value bodies for approval custody.
pub use circular_store::approval_codec::{
    ApprovalRestoreBody, ApprovalTarget, ProductRestoreNestedCodec, RestoreNestedCodec,
    approval_target_effect_bytes, decode_approval_body, decode_approval_terminal,
    encode_approval_body, encode_approval_terminal, requested_approval,
};

