use crate::daemon::declaration::malformed;
use crate::daemon::ledger;
use circular_core::{Boundary, Ceilings};
use circular_protocol::Partition;
use circular_protocol::declaration_payload::{Accepted, CommandResult, Rejected, decode_inject};
use circular_protocol::rejection_code::RejectionReason;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InjectionDisposition {
    Accepted,
    NoRun,
    UnknownMount,
    NotAccepting,
    Failed,
}

pub(crate) struct InjectionAnswer {
    disposition: InjectionDisposition,
    command_result: CommandResult,
}

impl InjectionAnswer {
    fn accepted() -> Self {
        Self {
            disposition: InjectionDisposition::Accepted,
            command_result: CommandResult::Accepted(Accepted::Nothing),
        }
    }

    pub(crate) fn failed(rejection: Rejected) -> Self {
        Self {
            disposition: InjectionDisposition::Failed,
            command_result: CommandResult::Rejected(rejection),
        }
    }

    fn no_run(rejection: Rejected) -> Self {
        Self {
            disposition: InjectionDisposition::NoRun,
            command_result: CommandResult::Rejected(rejection),
        }
    }

    fn unknown_mount(rejection: Rejected) -> Self {
        Self {
            disposition: InjectionDisposition::UnknownMount,
            command_result: CommandResult::Rejected(rejection),
        }
    }

    fn not_accepting(rejection: Rejected) -> Self {
        Self {
            disposition: InjectionDisposition::NotAccepting,
            command_result: CommandResult::Rejected(rejection),
        }
    }

    fn malformed(message: String) -> Self {
        Self {
            disposition: InjectionDisposition::Failed,
            command_result: malformed(message),
        }
    }

    pub(crate) const fn disposition(&self) -> InjectionDisposition {
        self.disposition
    }

    pub(crate) fn into_command_result(self) -> CommandResult {
        self.command_result
    }
}

pub(crate) fn answer_ingress(
    payload: &[u8],
    server: Option<&ledger::ServerIngress>,
) -> InjectionAnswer {
    match decode_inject(payload, Ceilings::for_boundary(Boundary::Wire)) {
        Ok(inject) => answer_decoded_ingress(inject, server),
        Err(rejection) => {
            InjectionAnswer::malformed(format!("the Inject payload is malformed: {rejection}"))
        }
    }
}

pub(crate) fn answer_decoded_ingress(
    inject: circular_protocol::declaration_payload::Inject,
    server: Option<&ledger::ServerIngress>,
) -> InjectionAnswer {
    let mount = circular_core::spelling::Quoted(&inject.mount.to_string()).to_string();
    let Some(run) = server else {
        return no_mount(&mount);
    };
    let Ok(origin) = circular_runtime::ExternalOrigin::try_new(inject.idempotency) else {
        return InjectionAnswer::failed(
            RejectionReason::Malformed.reject(
                Partition::EventInjection,
                "idempotency key is empty. An injection needs an origin to create an arrival"
                    .to_owned(),
            ),
        );
    };
    let payload = circular_actors::ProductPayload::new(
        circular_actors::GroundShape::try_new(circular_actors::Shape::Any).expect("Any is ground"),
        inject.payload,
    );
    match run.inject(&inject.mount, payload, origin) {
        Ok(()) => {
            InjectionAnswer::accepted()
        }
        Err(refusal) => {
            if matches!(refusal, ledger::IngressRefusal::OutOfDomain(_)) {
                run.diagnostics.send(format!(
                    "circular-daemon: Inject — mount {} refused: code {}",
                    mount,
                    RejectionReason::Malformed.number_in(Partition::EventInjection)
                ));
            }
            refused(run, &mount, refusal)
        }
    }
}

fn no_mount(mount: &str) -> InjectionAnswer {
    InjectionAnswer::no_run(RejectionReason::Unresolved.reject(
        Partition::EventInjection,
        format!("no mount named {} is registered", mount),
    ))
}

fn refused(
    run: &ledger::ServerIngress,
    mount: &str,
    refusal: ledger::IngressRefusal,
) -> InjectionAnswer {
    match refusal {
        crate::daemon::ledger::IngressRefusal::UnknownMount(reason) => {
            InjectionAnswer::unknown_mount(RejectionReason::Unresolved.reject(
                Partition::EventInjection,
                format!("no mount named {} is registered: {reason}", mount),
            ))
        }
        crate::daemon::ledger::IngressRefusal::NotAccepting(reason) => {
            let mut rejected = reason.rejection().reject(
                Partition::EventInjection,
                format!(
                    "mount {} resolved, but {}",
                    mount,
                    reason.rejection().message()
                ),
            );
            if reason == crate::kernel::actor::Closure::Pause {
                rejected = rejected.hint("this arrival was not recorded. Resend after Resume");
            }
            InjectionAnswer::not_accepting(rejected)
        }
        crate::daemon::ledger::IngressRefusal::OutOfDomain(reason) => {
            InjectionAnswer::failed(RejectionReason::Malformed.reject(Partition::EventInjection, format!(
                    "mount {} resolved, but {reason}",
                    mount
                )).hint(
                    "this arrival was not recorded. Send a value in the domain declared by this mount"
                        .to_owned(),
                ))
        }
        crate::daemon::ledger::IngressRefusal::IdentityConflict => {
            run.diagnostics.send(format!(
                "circular-daemon: Inject — mount {} refused: code {}",
                mount,
                RejectionReason::IdempotencyConflict.number_in(Partition::EventInjection)
            ));
            InjectionAnswer::failed(RejectionReason::IdempotencyConflict.reject(Partition::EventInjection, format!(
                    "mount {} resolved, but the receiving actor already recorded this idempotency key with a different value or receiving port",
                    mount
                )).hint(
                    "the first arrival recorded under this key is unchanged. This arrival was not recorded. Use a new key for a new action"
                        .to_owned(),
                ))
        }
        crate::daemon::ledger::IngressRefusal::Storage(reason) => {
            match run.recorder_stop() {
                Some(stop) => {
                    let code = stop.code();
                    InjectionAnswer::failed(Rejected {
                        code: code.number_in(Partition::EventInjection),
                        message: format!(
                            "mount {} resolved, but {}: {reason}",
                            mount,
                            code.message()
                        ),
                        hint: None,
                        at: None,
                    })
                }
                None => {
                    run.diagnostics.send(format!(
                        "circular-daemon: Inject — mount {} refused: code {}: {reason}",
                        mount,
                        RejectionReason::Unresolved.number_in(Partition::EventInjection)
                    ));
                    InjectionAnswer::failed(RejectionReason::Unresolved.reject(
                        Partition::EventInjection,
                        format!(
                            "mount {} resolved, but this arrival was not committed: {reason}",
                            mount
                        ),
                    ))
                }
            }
        }
    }
}

pub(crate) fn type_keys(
    request: circular_protocol::TypeKeys<
        circular_protocol::declaration_payload::PlanExportKey,
        circular_core::Value,
    >,
    server: Option<&ledger::ServerIngress>,
    reply: crate::harness_session::KeyReply,
) -> Result<(), InjectionAnswer> {
    let mount = circular_core::spelling::Quoted(&request.mount.to_string()).to_string();
    let run = server.ok_or_else(|| no_mount(&mount))?;
    run.type_keys(&request.mount, request.payload, reply)
        .map_err(|refusal| refused(run, &mount, refusal))
}

