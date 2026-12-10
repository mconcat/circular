use super::*;
impl WorldRead {
    fn ingress(
        &self,
    ) -> Result<Option<&ledger::ServerIngress>, crate::daemon::injection::InjectionAnswer> {
        if let Some(failure) = self.system.failure() {
            return Err(crate::daemon::injection::InjectionAnswer::failed(
                failure.reject(circular_protocol::Partition::EventInjection),
            ));
        }
        Ok(self.run().read().and_then(|run| run.ingress()))
    }
}
impl SharedWorld {
    pub(crate) fn inject(&self, payload: &[u8]) -> crate::daemon::injection::InjectionAnswer {
        self.recorded_input(|input| crate::daemon::injection::answer_ingress(payload, input))
    }
    fn recorded_input(
        &self,
        inject: impl FnOnce(Option<&ledger::ServerIngress>) -> crate::daemon::injection::InjectionAnswer,
    ) -> crate::daemon::injection::InjectionAnswer {
        let prefix = self.read();
        let input = match prefix.ingress() {
            Ok(input) => input,
            Err(refusal) => return refusal,
        };
        let answer = inject(input);
        self.publish_input_prefix();
        answer
    }
    pub(crate) fn inject_decoded(
        &self,
        request: circular_protocol::declaration_payload::Inject,
    ) -> crate::daemon::injection::InjectionAnswer {
        self.recorded_input(|input| {
            crate::daemon::injection::answer_decoded_ingress(request, input)
        })
    }
    pub(crate) fn type_keys(
        &self,
        request: circular_protocol::TypeKeys<
            circular_protocol::declaration_payload::PlanExportKey,
            circular_core::Value,
        >,
        reply: crate::harness_session::KeyReply,
    ) -> Result<(), crate::daemon::injection::InjectionAnswer> {
        crate::daemon::injection::type_keys(request, self.read().ingress()?, reply)
    }
    fn publish_input_prefix(&self) {
        self.prefix.rcu(|old| {
            if old.system.standing().is_some() {
                return Arc::clone(old);
            }
            let Some(advanced) = old.run().read().and_then(|run| run.advanced_input_prefix())
            else {
                return Arc::clone(old);
            };
            #[cfg(test)]
            self.note_prefix_publication();
            let mut next = (**old).clone();
            next.run_read = Some(Arc::new(advanced));
            Arc::new(next)
        });
    }
}
