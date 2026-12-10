use crate::daemon::query_catalog::{QueryCatalogState, QueryId};
use crate::daemon::replay::ReplayLens;
use crate::daemon::session::QUERY_RESULT;
use crate::kernel::system::{Pipeline, Stopped};
use circular_protocol::Partition;
use circular_protocol::rejection_code::RejectionReason;
#[path = "query_handlers.rs"]
pub(crate) mod handlers;
#[path = "query_pages.rs"]
pub(crate) mod pages;

use pages::{OpenProjectionQuery, projection_page, query_rejection, rejection};

#[derive(Default)]
pub(crate) struct OpenQueries {
    authoring: Vec<OpenAuthoringQuery>,
    projections: Vec<OpenProjectionQuery>,
    waiting: Vec<WaitingQuery>,
}

struct WaitingQuery {
    header: EnvelopeHeader,
    waiting: Waiting,
}

enum Waiting {
    Login {
        answer: tokio::sync::oneshot::Receiver<QueryResult>,
        cancellation: LoginCheckCancel,
    },
    Wire(WireAnswer),
}

struct LoginCheckCancel(engine::harness_login::LoginCancellation);
impl Drop for LoginCheckCancel {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

pub(crate) struct LoginCheck {
    pub(crate) targets: Vec<engine::harness_login::LoginTarget>,
    pub(crate) deadline: std::time::Instant,
    pub(crate) answer: Box<
        dyn FnOnce(&[circular_protocol::agent_harness_payload::HarnessLogin]) -> QueryResult + Send,
    >,
}

type WireAnswer = std::pin::Pin<Box<dyn Future<Output = Result<Prepared<WireAsk>, Rejected>>>>;

pub(crate) struct WireAsk {
    send: Box<dyn FnOnce(&Pipeline, std::sync::Arc<engine::wake::Wake>) -> Result<(), Stopped>>,
    answer: WireAnswer,
}

fn stopped_kernel() -> Rejected {
    handlers::unresolved_arrival("the actor kernel stopped before it received the request")
}

impl WireAsk {
    pub(crate) fn new<T: 'static>(
        send: impl FnOnce(&Pipeline, engine::wake::WakeReply<T>) -> Result<(), Stopped> + 'static,
        answer: impl FnOnce(T) -> Result<Prepared<WireAsk>, Rejected> + 'static,
    ) -> Self {
        let (reply, answered) = tokio::sync::oneshot::channel();
        Self {
            send: Box::new(move |pipeline, wake| {
                send(pipeline, engine::wake::WakeReply::new(reply, wake))
            }),
            answer: Box::pin(async move {
                let value = answered.await.map_err(|_| {
                    handlers::unresolved_arrival("the actor ended before it answered")
                })?;
                answer(value)
            }),
        }
    }
}

pub(crate) enum Prepared<Ask> {
    Page(QueryPage),
    Check(LoginCheck),
    Ask(Ask),
}

impl OpenQueries {
    pub(crate) fn contains(&self, correlation: u32) -> bool {
        self.authoring.iter().any(|q| q.correlation == correlation)
            || self
                .projections
                .iter()
                .any(|q| q.correlation == correlation)
            || self
                .waiting
                .iter()
                .any(|q| q.header.correlation() == correlation)
    }

    pub(crate) fn finish(&mut self, correlation: u32) {
        self.authoring.retain(|q| q.correlation != correlation);
        self.projections.retain(|q| q.correlation != correlation);
        self.waiting
            .retain(|q| q.header.correlation() != correlation);
    }

    pub(crate) fn apply_prepared(
        &mut self,
        header: EnvelopeHeader,
        prepared: Result<Prepared<WireAsk>, Rejected>,
        system: Option<&crate::daemon::root_execution::Execution>,
        wake: &std::sync::Arc<engine::wake::Wake>,
    ) -> Option<QueryResult> {
        match prepared {
            Ok(Prepared::Page(page)) => Some(QueryResult::Page(page)),
            Ok(Prepared::Check(check)) => self.wait(header, check, wake),
            Ok(Prepared::Ask(ask)) => match system {
                Some(system) => self.ask(header, ask, system, wake),
                None => Some(query_rejection(
                    RejectionReason::TargetMismatch,
                    "an inlet wire requires a pipeline session",
                )),
            },
            Err(reason) => Some(QueryResult::Rejected(reason)),
        }
    }

    pub(crate) fn wait(
        &mut self,
        header: EnvelopeHeader,
        check: LoginCheck,
        wake: &std::sync::Arc<engine::wake::Wake>,
    ) -> Option<QueryResult> {
        let (reply, answer) = tokio::sync::oneshot::channel();
        let reply = engine::wake::WakeReply::new(reply, wake.clone());
        let cancellation = engine::harness_login::LoginCancellation::default();
        let worker = cancellation.clone();
        let spawned = std::thread::Builder::new()
            .name("login-check".to_owned())
            .spawn(move || {
                let measured =
                    engine::harness_login::measure(&check.targets, check.deadline, &worker);
                reply.answer((check.answer)(&measured));
            });
        match spawned {
            Ok(_) => {
                self.waiting.push(WaitingQuery {
                    header,
                    waiting: Waiting::Login {
                        answer,
                        cancellation: LoginCheckCancel(cancellation),
                    },
                });
                None
            }
            Err(_) => Some(query_rejection(
                RejectionReason::QueryUnanswered,
                "the sign-in check could not start",
            )),
        }
    }

    pub(crate) fn ask(
        &mut self,
        header: EnvelopeHeader,
        ask: WireAsk,
        system: &crate::daemon::root_execution::Execution,
        wake: &std::sync::Arc<engine::wake::Wake>,
    ) -> Option<QueryResult> {
        let WireAsk { send, answer } = ask;
        match system
            .standing()
            .map(|owner| send(&owner.pipeline, wake.clone()))
        {
            Some(Ok(())) => {
                self.waiting.push(WaitingQuery {
                    header,
                    waiting: Waiting::Wire(answer),
                });
                None
            }
            _ => Some(QueryResult::Rejected(stopped_kernel())),
        }
    }

    pub(crate) fn answered(
        &mut self,
    ) -> Vec<(EnvelopeHeader, Result<Prepared<WireAsk>, Rejected>)> {
        use tokio::sync::oneshot::error::TryRecvError;
        let mut answered = Vec::new();
        for WaitingQuery { header, waiting } in std::mem::take(&mut self.waiting) {
            let waiting = match waiting {
                Waiting::Login {
                    mut answer,
                    cancellation,
                } => match answer.try_recv() {
                    Ok(result) => {
                        answered.push((
                            header,
                            match result {
                                QueryResult::Page(page) => Ok(Prepared::Page(page)),
                                QueryResult::Rejected(reason) => Err(reason),
                            },
                        ));
                        continue;
                    }
                    Err(TryRecvError::Closed) => {
                        answered.push((
                            header,
                            Err(rejection(
                                RejectionReason::QueryUnanswered,
                                "the sign-in check ended without an answer",
                            )),
                        ));
                        continue;
                    }
                    Err(TryRecvError::Empty) => Waiting::Login {
                        answer,
                        cancellation,
                    },
                },
                Waiting::Wire(mut answer) => {
                    match answer
                        .as_mut()
                        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
                    {
                        std::task::Poll::Ready(result) => {
                            answered.push((header, result));
                            continue;
                        }
                        std::task::Poll::Pending => Waiting::Wire(answer),
                    }
                }
            };
            self.waiting.push(WaitingQuery { header, waiting });
        }
        answered
    }

    pub(crate) fn close(&mut self, correlation: u32) -> QueryResult {
        let anchor = if let Some(index) = self
            .authoring
            .iter()
            .position(|q| q.correlation == correlation)
        {
            let open = self.authoring.remove(index);
            authoring_snapshot_anchor(&open.snapshot, open.project)
        } else if let Some(index) = self
            .projections
            .iter()
            .position(|q| q.correlation == correlation)
        {
            Ok(self.projections.remove(index).anchor().clone())
        } else {
            return query_rejection(
                RejectionReason::Unresolved,
                "there is no open page sequence for this correlation",
            );
        };
        match anchor {
            Ok(anchor) => QueryResult::Page(QueryPage {
                cut: None,
                folded_from: None,
                reached: None,
                anchor,
                items: Vec::new(),
                terminal: Terminal::Diagnostic(
                    circular_protocol::rejection_code::RejectionReason::ClosedByClient
                        .recorded_code(),
                ),
            }),
            Err(message) => query_rejection(RejectionReason::Malformed, &message),
        }
    }
}
use crate::daemon::{actor_access, actor_catalog, approval, ledger};
use circular_core::{Boundary, Ceilings, Value};
use circular_protocol::approval_payload::ApprovalProducerAvailability;
use circular_protocol::authoring_snapshot::current_revision_value;
#[cfg(test)]
use circular_protocol::declaration_payload::decode_query;
use circular_protocol::declaration_payload::{QueryPage, QueryResult, Rejected, Terminal};
use circular_protocol::{
    Cursor as FsmCursor, EnvelopeHeader, PageEnd as FsmPageEnd, PageStep as FsmPageStep,
    QueryCursorFsm,
};
use engine::authoring_assembly::ledger as authoring;
use engine::execution_profile::ProductExecutionProfile;

fn read_bound_of(
    standing: &ledger::ServerRead,
    upto: &circular_protocol::replay_payload::LogCut,
) -> Result<ledger::ReadBound, String> {
    standing.read_bound(&runtime_cut(upto)?)
}

pub(crate) fn runtime_cut(
    upto: &circular_protocol::replay_payload::LogCut,
) -> Result<circular_runtime::LogCut, String> {
    let mut components = Vec::with_capacity(upto.components.len());
    for component in &upto.components {
        let actor = circular_runtime::product_identity::named_actor_from_wire(&component.actor)
            .map_err(|error| format!("upto actor: {error:?}"))?;
        components.push((
            actor.as_actor_id(),
            circular_core::ArrivalIndex::new(component.index),
        ));
    }
    Ok(circular_runtime::LogCut::new(components))
}

pub(crate) struct QueryRequestContext<'a> {
    pub(crate) settings: &'a crate::daemon::harness_settings::RootSettings,
    pub(crate) run: crate::daemon::read_world::RunRead<'a>,
    pub(crate) replay_lens: Option<&'a ReplayLens>,
    pub(crate) authoring: &'a authoring::AuthoringState,
    pub(crate) system: &'a crate::daemon::root_execution::Execution,
    pub(crate) execution: &'a ProductExecutionProfile,
    pub(crate) state_directory: &'a std::path::Path,
    pub(crate) authoring_queries: &'a mut OpenQueries,
    pub(crate) wake: &'a std::sync::Arc<engine::wake::Wake>,
}

/// The immutable sources already held by this request. A handler cannot mutate
/// the session's other queries; retained cursors are owned separately below.
pub(crate) struct QuerySources<'a> {
    settings: &'a crate::daemon::harness_settings::RootSettings,
    run: crate::daemon::read_world::RunRead<'a>,
    bound: Option<ledger::ReadBound>,
    authoring: &'a authoring::AuthoringState,
    system: &'a crate::daemon::root_execution::Execution,
    execution: &'a ProductExecutionProfile,
    state_directory: &'a std::path::Path,
}

impl QuerySources<'_> {
    fn published(&self) -> Result<&crate::kernel::system::SystemPublication, Rejected> {
        match &self.run {
            crate::daemon::read_world::RunRead::Run { publication, .. } => Ok(publication),
            crate::daemon::read_world::RunRead::NoRun { .. } => {
                Err(no_standing_pipeline_rejection())
            }
        }
    }
}

type ProjectionHandler = fn(
    &circular_protocol::declaration_payload::Query,
    &QuerySources<'_>,
) -> Result<ledger::projection::ProjectionSnapshot, Rejected>;

#[derive(Clone, Copy)]
pub(crate) struct RecordQueryHandler {
    pub(crate) admit: fn(&circular_protocol::declaration_payload::Query) -> Result<(), Rejected>,
    pub(crate) capture: fn(
        &circular_protocol::declaration_payload::Query,
        &std::path::Path,
        &mut dyn FnMut() -> crate::daemon::subscription::records::Sources,
    ) -> Result<ledger::projection::ProjectionSnapshot, Rejected>,
}

#[derive(Clone, Copy)]
pub(crate) enum QueryHandler {
    Daemon(
        fn(
            circular_protocol::declaration_payload::Query,
            &crate::daemon::session::DaemonHands,
        ) -> Result<QueryPage, Rejected>,
    ),
    Catalog,
    Immediate(
        fn(
            circular_protocol::declaration_payload::Query,
            &QuerySources<'_>,
        ) -> Result<QueryPage, Rejected>,
    ),
    Retained(
        fn(
            u32,
            circular_protocol::declaration_payload::Query,
            &QuerySources<'_>,
            &mut Vec<OpenAuthoringQuery>,
        ) -> QueryResult,
    ),
    DaemonCheck(
        fn(
            circular_protocol::declaration_payload::Query,
            &crate::daemon::session::DaemonHands,
        ) -> Result<Prepared<WireAsk>, Rejected>,
    ),
    ImmediateCheck(
        fn(
            circular_protocol::declaration_payload::Query,
            &QuerySources<'_>,
        ) -> Result<Prepared<WireAsk>, Rejected>,
    ),
    Projection(ProjectionHandler),
    Records(RecordQueryHandler),
}

impl QueryHandler {
    #[cfg(test)]
    pub(crate) fn record_reader(self) -> Option<RecordQueryHandler> {
        match self {
            Self::Records(reader) => Some(reader),
            _ => None,
        }
    }
}

/// Resolve a registered query. Retained continuations read their original cut,
/// even when the live run or replay lens has changed since the first page.
#[cfg(test)]
pub(crate) fn prepare_query(
    header: EnvelopeHeader,
    payload: &[u8],
    context: QueryRequestContext<'_>,
) -> QueryResult {
    match decode_query(payload, Ceilings::for_boundary(Boundary::Wire)) {
        Ok(query) => prepare_decoded_query(header, query, context)
            .expect("these tests read queries that answer at once"),
        Err(rejection) => query_rejection(RejectionReason::Malformed, &format!("{rejection:?}")),
    }
}

#[cfg(test)]
fn prepare_decoded_query(
    header: EnvelopeHeader,
    query: circular_protocol::declaration_payload::Query,
    context: QueryRequestContext<'_>,
) -> Option<QueryResult> {
    let registration = crate::daemon::query_catalog::registration(&query.name);
    prepare_registered_query(header, query, registration, context)
}

pub(crate) fn prepare_registered_query(
    header: EnvelopeHeader,
    mut query: circular_protocol::declaration_payload::Query,
    registration: Option<crate::daemon::query_catalog::QueryRegistration>,
    context: QueryRequestContext<'_>,
) -> Option<QueryResult> {
    let QueryRequestContext {
        settings,
        mut run,
        replay_lens,
        authoring,
        system,
        execution,
        state_directory,
        authoring_queries,
        wake,
    } = context;
    if matches!(&run, crate::daemon::read_world::RunRead::Run { publication, .. }
        if publication.applied == crate::kernel::system::Applied::At(circular_core::RevisionEpochId::EMPTY))
    {
        run = crate::daemon::read_world::RunRead::NoRun {
            publication: run.publication().cloned(),
        };
    }
    let mut sources = QuerySources {
        settings,
        run,
        bound: None,
        authoring,
        system,
        execution,
        state_directory,
    };
    let server = sources.run.read();
    if query.since.is_some()
        && !registration.is_some_and(|registration| registration.accepts_since())
    {
        return Some(query_rejection(
            RejectionReason::Malformed,
            "this query does not accept since",
        ));
    }
    let bounded = registration.is_some_and(|registration| {
        matches!(
            registration.id(),
            QueryId::Rollup
                | QueryId::ArrivalScan
                | QueryId::ActorEvents
                | QueryId::ActorLatestEmissions
                | QueryId::PipelineHealth
                | QueryId::DeadLetters
                | QueryId::Transitions
                | QueryId::Records
        )
    });
    let accepts_upto = bounded
        || registration.is_some_and(|registration| registration.id() == QueryId::AuthoringSnapshot);
    if query.upto.is_some() && !accepts_upto {
        return Some(query_rejection(
            RejectionReason::Malformed,
            "this query does not accept upto",
        ));
    }
    let historical = if registration.is_some_and(|r| {
        matches!(
            r.id(),
            QueryId::AuthoringSnapshot | QueryId::AuthoringActorPorts
        )
    }) {
        match handlers::authoring_at(&mut query, &sources) {
            Ok(state) => state,
            Err(reason) => return Some(QueryResult::Rejected(reason)),
        }
    } else {
        None
    };
    if let Some(state) = &historical {
        sources.authoring = state;
    }
    if query.lens.is_some() && !bounded {
        return Some(query_rejection(
            RejectionReason::Malformed,
            "this query does not accept a lens",
        ));
    }
    let read_bound = match (query.upto.as_ref(), replay_lens) {
        (Some(upto), _) if bounded => {
            let Some(standing) = server else {
                return Some(QueryResult::Rejected(no_standing_pipeline_rejection()));
            };
            match read_bound_of(standing, upto) {
                Ok(bound) => Some((standing, bound)),
                Err(reason) => {
                    return Some(query_rejection(RejectionReason::Unresolved, &reason));
                }
            }
        }
        (None, Some(lens)) if bounded => match server {
            Some(standing) if standing.stream().get() == lens.stream() => {
                Some((standing, lens.position().clone()))
            }
            _ => {
                return Some(query_rejection(
                    RejectionReason::Unresolved,
                    "the stream used by this replay is no longer available",
                ));
            }
        },
        _ => None,
    };
    sources.bound = read_bound.as_ref().map(|(_, bound)| bound.clone());
    let is_projection =
        registration.is_some_and(|registration| registration.uses_immutable_pager());
    if (is_projection
        && authoring_queries
            .authoring
            .iter()
            .any(|entry| entry.correlation == header.correlation()))
        || (!is_projection
            && authoring_queries
                .projections
                .iter()
                .any(|entry| entry.correlation == header.correlation()))
    {
        return Some(query_rejection(
            RejectionReason::Malformed,
            "query registration differs from the retained cursor",
        ));
    }
    let Some(registration) = registration else {
        return Some(query_rejection(
            RejectionReason::Unresolved,
            &format!("no query named {:?} is registered", query.name),
        ));
    };
    Some(match registration.handler() {
        QueryHandler::Catalog => {
            handlers::catalog(query, &sources).map_or_else(QueryResult::Rejected, QueryResult::Page)
        }
        QueryHandler::Daemon(_) | QueryHandler::DaemonCheck(_) => query_rejection(
            RejectionReason::TargetMismatch,
            "query requires a daemon session",
        ),
        QueryHandler::Immediate(prepare) => {
            prepare(query, &sources).map_or_else(QueryResult::Rejected, QueryResult::Page)
        }
        QueryHandler::ImmediateCheck(prepare) => {
            return authoring_queries.apply_prepared(
                header,
                prepare(query, &sources),
                Some(system),
                wake,
            );
        }
        QueryHandler::Retained(prepare) => prepare(
            header.correlation(),
            query,
            &sources,
            &mut authoring_queries.authoring,
        ),
        QueryHandler::Projection(capture) => {
            projection_page(
                header.correlation(),
                &query,
                &mut authoring_queries.projections,
                || capture(&query, &sources),
            )
        }
        QueryHandler::Records(reader) => {
            let live = crate::daemon::subscription::records::Sources::from_parts(
                server,
                Some(system),
                authoring.creation(),
            );
            let records = match &read_bound {
                None => Ok(live),
                Some((standing, bound)) if query.upto.is_some() => live.with_upto(standing, bound),
                Some((standing, bound)) => live.within(standing, bound),
            };
            let records = match records {
                Ok(records) => records,
                Err(reason) => return Some(query_rejection(RejectionReason::Unresolved, &reason)),
            };
            prepare_registered_record_query(
                header.correlation(),
                &query,
                reader,
                state_directory,
                authoring_queries,
                || records.clone(),
            )
        }
    })
}

#[cfg(test)]
pub(crate) fn prepare_record_query(
    correlation: u32,
    query: &circular_protocol::declaration_payload::Query,
    directory: &std::path::Path,
    open: &mut OpenQueries,
    sources: impl FnMut() -> crate::daemon::subscription::records::Sources,
) -> QueryResult {
    let Some(reader) = crate::daemon::query_catalog::registration(&query.name)
        .and_then(|registration| registration.handler().record_reader())
    else {
        return query_rejection(
            RejectionReason::Malformed,
            "query is not a registered immutable record reader",
        );
    };
    prepare_registered_record_query(correlation, query, reader, directory, open, sources)
}

pub(crate) fn prepare_registered_record_query(
    correlation: u32,
    query: &circular_protocol::declaration_payload::Query,
    reader: RecordQueryHandler,
    directory: &std::path::Path,
    open: &mut OpenQueries,
    mut sources: impl FnMut() -> crate::daemon::subscription::records::Sources,
) -> QueryResult {
    if let Err(rejection) = (reader.admit)(query) {
        return QueryResult::Rejected(rejection);
    }
    projection_page(correlation, query, &mut open.projections, || {
        (reader.capture)(query, directory, &mut sources)
    })
}

fn no_standing_pipeline_rejection() -> Rejected {
    let reason = RejectionReason::NoStandingPipeline;
    rejection(reason, reason.message())
}

fn query_result_encoding_failed_with_reason(error: &circular_core::CodecError) -> QueryResult {
    QueryResult::Rejected(crate::daemon::session::encoding_rejection(
        Partition::Query,
        error,
    ))
}

/// Encode and write an owned query result after releasing World.
pub(crate) fn answer_query(
    stream: &mut impl circular_transport::LocalByteStream<Error = std::io::Error>,
    header: EnvelopeHeader,
    result: QueryResult,
) -> Result<(), circular_transport::SessionIoError> {
    crate::daemon::session::answer_encoded(
        stream,
        header,
        QUERY_RESULT,
        result.encode(Ceilings::for_boundary(Boundary::Wire)),
    )
}

pub(crate) fn agent_harnesses_page(
    registry: &engine::harness_adapter::HarnessRegistry,
    harness_path: Option<&str>,
    state_directory: &std::path::Path,
    standing: &[(
        circular_runtime::AgentHarnessName,
        circular_runtime::NormalizedPath,
        std::collections::BTreeMap<String, String>,
        Option<circular_protocol::agent_harness_payload::HarnessPool>,
    )],
    saved: &[crate::daemon::environment::AgentHarnessBinding],
    applications: std::collections::BTreeMap<String, Value>,
    mut logins: impl FnMut(bool, usize) -> Vec<circular_protocol::agent_harness_payload::HarnessLogin>,
) -> QueryPage {
    use circular_protocol::agent_harness_payload::{AgentHarnessRow, agent_harness_row_value};
    fn row<'a>(
        rows: &'a mut std::collections::BTreeMap<String, AgentHarnessRow>,
        name: &str,
    ) -> &'a mut AgentHarnessRow {
        rows.entry(name.to_owned())
            .or_insert_with(|| AgentHarnessRow {
                application: Value::Null,
                name: name.to_owned(),
                program: None,
                saved: None,
                settings: Default::default(),
                saved_settings: Default::default(),
                pool: None,
                saved_pool: None,
                login: None,
                saved_login: None,
                version: None,
            })
    }
    let text = |path: &std::path::Path| path.to_string_lossy().into_owned();
    let home = super::environment::binding_home().ok();
    let version = |name: &str, program: &std::path::Path| {
        registry
            .get(name)
            .and_then(|declaration| match home.as_deref() {
                Some(home) => {
                    declaration.probe_version(program, harness_path, state_directory, home)
                }
                None => declaration.version().map(|v| v.unknown()),
            })
    };
    let mut rows = std::collections::BTreeMap::new();
    for (index, (name, program, settings, pool)) in standing.iter().enumerate() {
        let entry = row(&mut rows, name.as_str());
        entry.pool = pool.clone();
        entry.settings = settings.clone();
        entry.program = Some(text(program.as_path()));
        entry.login = Some(logins(false, index));
        entry.version = version(name.as_str(), program.as_path());
    }
    for (index, binding) in saved.iter().enumerate() {
        let entry = row(&mut rows, binding.name());
        entry.saved_pool = binding.pool.clone();
        entry.saved_settings = binding.authored_settings().clone();
        entry.saved = Some(text(binding.program()));
        entry.saved_login = Some(logins(true, index));
        if entry.version.is_none() {
            entry.version = version(binding.name(), binding.program());
        }
    }
    for (name, application) in applications {
        row(&mut rows, &name).application = application;
    }
    let items = rows
        .values()
        .map(agent_harness_row_value)
        .collect::<Vec<_>>();
    QueryPage {
        cut: None,
        folded_from: None,
        reached: None,
        anchor: Value::Array(items.clone()),
        items,
        terminal: Terminal::Complete,
    }
}

fn agent_harness_candidates_page(
    detected: Vec<crate::daemon::environment::DetectedHarness>,
    mut logins: impl FnMut(usize) -> Vec<circular_protocol::agent_harness_payload::HarnessLogin>,
) -> Result<QueryPage, String> {
    let items = detected
        .into_iter()
        .enumerate()
        .map(|(index, candidate)| {
            let mut entries = vec![
                ("name", Value::string(candidate.declaration.name())),
                (
                    "transports",
                    Value::array(
                        candidate
                            .declaration
                            .transports()
                            .map(|transport| Value::string(transport.as_str())),
                    ),
                ),
                (
                    "config_keys",
                    Value::array(candidate.declaration.config_keys().map(Value::string)),
                ),
                ("settings", candidate.settings),
                (
                    "found",
                    candidate.program.as_ref().map_or(Value::Null, |program| {
                        Value::String(program.to_string_lossy().into_owned())
                    }),
                ),
                (
                    "login",
                    circular_protocol::agent_harness_payload::harness_logins_value(&logins(index)),
                ),
            ];
            if let Some(version) = candidate.version {
                entries.push(("version", version.value()));
            }
            Value::object(entries).map_err(|error| format!("agent harness candidate: {error:?}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(QueryPage {
        cut: None,
        folded_from: None,
        reached: None,
        anchor: Value::Null,
        items,
        terminal: Terminal::Complete,
    })
}

#[derive(Clone, Debug)]
pub(crate) struct OpenAuthoringQuery {
    correlation: u32,
    snapshot: authoring::AuthoringSnapshot,
    project: [u8; 32],
    cursor: QueryCursorFsm<
        &'static str,
        Option<Vec<u8>>,
        Vec<circular_protocol::declaration_payload::ScopeSegment>,
        usize,
    >,
}

pub(crate) fn authoring_snapshot_page(
    correlation: u32,
    project: [u8; 32],
    query: circular_protocol::declaration_payload::Query,
    capture: impl FnOnce(
        Vec<circular_protocol::declaration_payload::ScopeSegment>,
    ) -> Result<authoring::AuthoringSnapshot, String>,
    open: &mut Vec<OpenAuthoringQuery>,
) -> QueryResult {
    let scope = match authoring_snapshot_scope(query.args) {
        Ok(scope) => scope,
        Err(message) => {
            return QueryResult::Rejected(
                RejectionReason::Malformed.reject(Partition::Query, message),
            );
        }
    };
    let (limit, supplied_cursor) = match query.page {
        None => (pages::DEFAULT_PAGE_LIMIT.get(), None),
        Some(page) => {
            let limit = match usize::try_from(page.limit.get()) {
                Ok(limit) => limit,
                Err(_) => {
                    return QueryResult::Rejected(RejectionReason::Malformed.reject(
                        Partition::Query,
                        "authoring-snapshot page limit is too large for this process".to_owned(),
                    ));
                }
            };
            let cursor = match page.cursor {
                None => None,
                Some(Value::Int(value)) if value >= 0 => match usize::try_from(value) {
                    Ok(offset) => Some(offset),
                    Err(_) => {
                        return QueryResult::Rejected(RejectionReason::Malformed.reject(
                            Partition::Query,
                            "authoring-snapshot cursor is too large for this process".to_owned(),
                        ));
                    }
                },
                Some(_) => {
                    return QueryResult::Rejected(RejectionReason::Malformed.reject(
                        Partition::Query,
                        "authoring-snapshot cursor must be a non-negative Int".to_owned(),
                    ));
                }
            };
            (limit, cursor)
        }
    };

    let existing = open
        .iter()
        .position(|entry| entry.correlation == correlation);
    let (snapshot, project, offset, is_new, mut cursor, request) = match (existing, supplied_cursor)
    {
        (None, None) => match capture(scope.clone()) {
            Ok(snapshot) => {
                let cursor = QueryCursorFsm::new(
                    "authoring-snapshot",
                    snapshot.authoring_revision.clone(),
                    scope.clone(),
                );
                (
                    snapshot,
                    project,
                    0,
                    true,
                    cursor,
                    FsmPageStep::First { limit },
                )
            }
            Err(rejection) => {
                return QueryResult::Rejected(
                    RejectionReason::Unresolved.reject(Partition::Query, rejection.to_string()),
                );
            }
        },
        (Some(index), Some(offset)) => {
            let entry = &open[index];
            (
                entry.snapshot.clone(),
                entry.project,
                offset,
                false,
                entry.cursor.clone(),
                FsmPageStep::Continue {
                    limit,
                    cursor: FsmCursor::new(
                        entry.snapshot.authoring_revision.clone(),
                        scope.clone(),
                        offset,
                    ),
                },
            )
        }
        (Some(_), None) => {
            return QueryResult::Rejected(RejectionReason::Malformed.reject(
                Partition::Query,
                "authoring-snapshot restarted a live correlation without its cursor".to_owned(),
            ));
        }
        (None, Some(_)) => {
            return QueryResult::Rejected(RejectionReason::Malformed.reject(
                Partition::Query,
                "authoring-snapshot cursor has no retained immutable snapshot".to_owned(),
            ));
        }
    };

    if offset > snapshot.items.len() {
        return QueryResult::Rejected(RejectionReason::Malformed.reject(
            Partition::Query,
            "authoring-snapshot cursor is past the end of the retained item list".to_owned(),
        ));
    }
    let maximum = offset.saturating_add(limit).min(snapshot.items.len());
    let anchor = match authoring_snapshot_anchor(&snapshot, project) {
        Ok(anchor) => anchor,
        Err(message) => {
            return QueryResult::Rejected(
                RejectionReason::Malformed.reject(Partition::Query, message),
            );
        }
    };
    let result = pages::fit_page(
        snapshot.items[offset..maximum].iter().cloned().map(Ok),
        |items| {
            let end = offset + items.len();
            QueryPage {
                cut: None,
                folded_from: None,
                reached: None,
                anchor: anchor.clone(),
                items: items.to_vec(),
                terminal: if end < snapshot.items.len() {
                    Terminal::More(Value::Int(i64::try_from(end).unwrap_or(i64::MAX)))
                } else {
                    Terminal::Complete
                },
            }
        },
    );
    let QueryResult::Page(page) = &result else {
        if let Some(index) = existing {
            open.remove(index);
        }
        return result;
    };
    let end = offset + page.items.len();
    let more = end < snapshot.items.len();
    let page_end: FsmPageEnd<FsmCursor<Option<Vec<u8>>, Vec<_>, usize>, ()> = if more {
        FsmPageEnd::More {
            next: FsmCursor::new(snapshot.authoring_revision.clone(), scope, end),
        }
    } else {
        FsmPageEnd::Complete
    };
    if let Err(reason) = cursor.page(&"authoring-snapshot", &request, page_end) {
        return QueryResult::Rejected(RejectionReason::Malformed.reject(
            Partition::Query,
            format!("authoring-snapshot cursor transition rejected: {reason:?}"),
        ));
    }
    if more {
        if is_new {
            open.push(OpenAuthoringQuery {
                correlation,
                snapshot: snapshot.clone(),
                project,
                cursor,
            });
        } else if let Some(index) = existing {
            open[index].cursor = cursor;
        }
    } else if let Some(index) = existing {
        open.remove(index);
    }

    result
}

use crate::authoring_read::{authoring_snapshot_anchor, authoring_snapshot_scope};

