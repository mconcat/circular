use std::collections::BTreeSet;

use super::ids::*;
use super::ingress::*;
use super::protocol::*;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PeerAdapterCapabilities {
    advertisement: PeerAdvertisementMode,
    idle_wakeup: bool,
    active_turn_inject: bool,
    reply_address: PeerReplyAddressMode,
    delivery_status: BTreeSet<DeliveryDisposition>,
    receive_cursor: PeerReceiveCursorMode,
    provider_dedupe: bool,
    remote_realms: bool,
}

impl PeerAdapterCapabilities {
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        advertisement: PeerAdvertisementMode,
        idle_wakeup: bool,
        active_turn_inject: bool,
        reply_address: PeerReplyAddressMode,
        delivery_status: impl IntoIterator<Item = DeliveryDisposition>,
        receive_cursor: PeerReceiveCursorMode,
        provider_dedupe: bool,
        remote_realms: bool,
    ) -> Self {
        Self {
            advertisement,
            idle_wakeup,
            active_turn_inject,
            reply_address,
            delivery_status: delivery_status.into_iter().collect(),
            receive_cursor,
            provider_dedupe,
            remote_realms,
        }
    }

    #[must_use]
    pub const fn advertisement(&self) -> PeerAdvertisementMode {
        self.advertisement
    }

    #[must_use]
    pub const fn idle_wakeup(&self) -> bool {
        self.idle_wakeup
    }

    #[must_use]
    pub const fn active_turn_inject(&self) -> bool {
        self.active_turn_inject
    }

    #[must_use]
    pub const fn reply_address(&self) -> PeerReplyAddressMode {
        self.reply_address
    }

    #[must_use]
    pub const fn delivery_status(&self) -> &BTreeSet<DeliveryDisposition> {
        &self.delivery_status
    }

    #[must_use]
    pub const fn receive_cursor(&self) -> PeerReceiveCursorMode {
        self.receive_cursor
    }

    #[must_use]
    pub const fn provider_dedupe(&self) -> bool {
        self.provider_dedupe
    }

    #[must_use]
    pub const fn remote_realms(&self) -> bool {
        self.remote_realms
    }
}

/// One provider adapter surface. Provider-specific registration and callback details stay behind it.
pub trait PeerAdapter {
    /// Wake the receive owner after admitting a provider envelope.
    fn set_receive_waker(&mut self, _waker: std::task::Waker) {}

    fn name(&self) -> &PeerAdapterName;

    fn capabilities(&self) -> &PeerAdapterCapabilities;

    fn bind(
        &mut self,
        request: BindRequest,
        resume: &crate::BindResume,
    ) -> Result<PeerBinding, PeerFailure>;

    fn send(&mut self, request: SendRequest) -> Result<SubmissionReceipt, PeerFailure>;

    fn receive(
        &mut self,
        binding: &PeerBindingId,
        after: Option<PeerCursor>,
    ) -> Result<PeerEventStream, PeerFailure>;

    fn acknowledge_receive(
        &mut self,
        committed: DurablyCommittedPeerEvent,
    ) -> Result<AdmittedPeerEvent, PeerAcknowledgeError>;

    /// Pending events remain available to Receive/Acknowledge: release returns
    /// BindingHasPendingEvents until their custody has been resolved.
    fn unbind(&mut self, binding: &PeerBindingId) -> Result<UnbindReceipt, PeerFailure>;

    /// Stop advertising and release underlying resources when the host port unbinds
    /// without issuing a `PeerEffect::Unbind`. When `close_now` is false, already
    /// handed envelopes remain available for `acknowledge_receive`.
    fn deactivate(&mut self, _close_now: bool) {}
}
