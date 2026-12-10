//! Registered query implementations. Discovery and dispatch use the same row;
//! handlers decode the query-specific carriers after common argument and paging admission.
use super::*;
use crate::daemon::environment::{AgentHarnessBinding, binding_home, login_targets};
use circular_protocol::agent_harness_payload::HarnessLogin;
use circular_protocol::declaration_payload::Query;
use circular_protocol::rejection_code::RejectionReason;
use engine::harness_login::LoginTarget;

pub(crate) fn authoring_snapshot(
    correlation: u32,
    query: Query,
    sources: &QuerySources<'_>,
    open: &mut Vec<OpenAuthoringQuery>,
) -> QueryResult {
    authoring_snapshot_page(
        correlation,
        sources.authoring.creation().project,
        query,
        |scope| {
            sources
                .authoring
                .snapshot(scope)
                .map_err(|reason| reason.to_string())
        },
        open,
    )
}

pub(super) fn authoring_at(
    query: &mut Query,
    sources: &QuerySources<'_>,
) -> Result<Option<authoring::AuthoringState>, Rejected> {
    let Value::Object(object) = query.args.clone() else {
        return Err(rejection(
            RejectionReason::Malformed,
            "Pass an object to this authoring query",
        ));
    };
    let mut fields = object.into_map();
    let revision = fields.remove("declaration_revision");
    query.args = Value::Object(circular_core::ObjectValue::from_map(fields));
    let revision = match (revision, query.upto.as_ref()) {
        (Some(Value::UInt(revision)), None) if revision > 0 => Some(revision),
        (Some(_), _) => {
            return Err(rejection(
                RejectionReason::Malformed,
                "declaration_revision must be a nonzero UInt without upto",
            ));
        }
        (None, Some(upto)) => {
            let standing = sources
                .run
                .read()
                .ok_or_else(no_standing_pipeline_rejection)?;
            let revision = read_bound_of(standing, upto)
                .and_then(|bound| standing.authoring_revision_within(&bound))
                .and_then(|revision| {
                    revision.ok_or_else(|| "the cut contains no accepted edit revision".to_owned())
                })
                .map_err(|message| rejection(RejectionReason::Unresolved, &message))?;
            Some(revision.get())
        }
        (None, None) => None,
    };
    revision
        .map(|revision| {
            let view = sources
                .system
                .read_view()
                .map_err(|e| format!("{e:?}"))?
                .ok_or("the root has no journal view")?;
            crate::kernel::edit::authoring_at(&view, circular_core::RevisionEpochId::new(revision))
        })
        .transpose()
        .map_err(|message| rejection(RejectionReason::Unresolved, &message))
}

fn page(result: Result<QueryPage, String>, reason: RejectionReason) -> Result<QueryPage, Rejected> {
    result.map_err(|message| rejection(reason, &message))
}

pub(crate) fn complete(anchor: Value, items: Vec<Value>) -> QueryPage {
    QueryPage {
        cut: None,
        folded_from: None,
        reached: None,
        anchor,
        items,
        terminal: Terminal::Complete,
    }
}

fn login_deadline(query: &Query) -> Result<Option<std::time::Instant>, Rejected> {
    let malformed = || {
        rejection(
            RejectionReason::Malformed,
            &format!(
                "{} takes Null args or {{login: {{budget_ms}}}} with a positive budget",
                query.name
            ),
        )
    };
    let Value::Object(args) = &query.args else {
        return match query.args {
            Value::Null => Ok(None),
            _ => Err(malformed()),
        };
    };
    let Some(Value::Object(login)) = args.get("login").filter(|_| args.len() == 1) else {
        return Err(malformed());
    };
    let Some(Value::UInt(budget)) = login.get("budget_ms").filter(|_| login.len() == 1) else {
        return Err(malformed());
    };
    if *budget == 0 {
        return Err(malformed());
    }
    std::time::Instant::now()
        .checked_add(std::time::Duration::from_millis(*budget))
        .map(Some)
        .ok_or_else(malformed)
}

#[derive(Default)]
struct LoginTargets(Vec<LoginTarget>);

impl LoginTargets {
    fn add(&mut self, targets: Vec<LoginTarget>) -> Vec<usize> {
        targets
            .into_iter()
            .map(|target| {
                self.0
                    .iter()
                    .position(|held| held.same_as(&target))
                    .unwrap_or_else(|| {
                        self.0.push(target);
                        self.0.len() - 1
                    })
            })
            .collect()
    }

    fn for_rows<Row>(
        &mut self,
        rows: &[Row],
        targets: impl Fn(&Row) -> Vec<LoginTarget>,
    ) -> impl Fn(&[HarnessLogin], usize) -> Vec<HarnessLogin> + Send + 'static {
        let indices: Vec<_> = rows.iter().map(|row| self.add(targets(row))).collect();
        move |measured, row| indices[row].iter().map(|&i| measured[i].clone()).collect()
    }

    fn read<Ask>(
        self,
        deadline: Option<std::time::Instant>,
        answer: impl FnOnce(&[circular_protocol::agent_harness_payload::HarnessLogin]) -> QueryResult
        + Send
        + 'static,
    ) -> Result<Prepared<Ask>, Rejected> {
        match deadline {
            None => match answer(
                &self
                    .0
                    .iter()
                    .map(engine::harness_login::LoginTarget::unchecked)
                    .collect::<Vec<_>>(),
            ) {
                QueryResult::Page(page) => Ok(Prepared::Page(page)),
                QueryResult::Rejected(rejected) => Err(rejected),
            },
            Some(deadline) => Ok(Prepared::Check(LoginCheck {
                targets: self.0,
                deadline,
                answer: Box::new(answer),
            })),
        }
    }
}

pub(crate) fn agent_harnesses(
    query: Query,
    sources: &QuerySources<'_>,
) -> Result<Prepared<WireAsk>, Rejected> {
    let deadline = login_deadline(&query)?;
    let serving = sources.system.serving();
    let standing = match (serving.is_ok(), sources.run.publication()) {
        (true, Some(publication)) => publication.harnesses.clone(),
        _ => std::sync::Arc::new(Vec::new()),
    };
    let directory = sources.settings.directory();
    let saved = crate::daemon::environment::configured_agent_harnesses(
        &sources.execution.authoring_bindings().harnesses,
        directory,
    )
    .map_err(|reason| rejection(RejectionReason::Unresolved, &reason))?;
    let saved_harness_path = saved.harness_path.clone();
    let harness_path = tokio::sync::watch::channel(saved.harness_path).1;
    let saved = saved.rows;
    let registry = sources.execution.authoring_bindings().harnesses.clone();
    let applications = sources.settings.applications(serving.is_err());
    let mut targets = LoginTargets::default();
    let standing_logins = targets.for_rows(&standing, |(name, program, settings, pool)| {
        let Some(declaration) = sources
            .execution
            .authoring_bindings()
            .harnesses
            .get(name.as_str())
        else {
            return Vec::new();
        };
        login_targets(
            declaration,
            directory,
            &harness_path,
            Some(program.as_path()),
            settings,
            pool.as_ref(),
        )
    });
    let saved_logins = targets.for_rows(&saved, |binding| {
        binding.login_targets(directory, &harness_path)
    });
    let state_dir = directory.to_path_buf();
    targets.read(deadline, move |rows| {
        QueryResult::Page(agent_harnesses_page(
            &registry,
            saved_harness_path.as_deref(),
            &state_dir,
            &standing,
            &saved,
            applications,
            |is_saved, index| {
                if is_saved {
                    saved_logins(rows, index)
                } else {
                    standing_logins(rows, index)
                }
            },
        ))
    })
}

pub(crate) fn agent_harness_candidates(
    query: Query,
    daemon: &crate::daemon::session::DaemonHands,
) -> Result<Prepared<WireAsk>, Rejected> {
    let deadline = login_deadline(&query)?;
    let directory = daemon.settings.directory();
    let detected =
        crate::daemon::environment::detected_agent_harnesses(&daemon.settings.harnesses, directory)
            .map_err(|reason| rejection(RejectionReason::Unresolved, &reason))?;
    let mut targets = LoginTargets::default();
    let harness_path = tokio::sync::watch::channel(detected.harness_path).1;
    let detected = detected.rows;
    let logins = targets.for_rows(&detected, |candidate| {
        login_targets(
            &candidate.declaration,
            directory,
            &harness_path,
            candidate.program.as_deref(),
            &crate::daemon::environment::default_settings(&candidate.declaration),
            None,
        )
    });
    targets.read(deadline, move |rows| {
        agent_harness_candidates_page(detected, |index| logins(rows, index)).map_or_else(
            |reason| QueryResult::Rejected(rejection(RejectionReason::Unresolved, &reason)),
            QueryResult::Page,
        )
    })
}

pub(crate) fn pipeline_health(_: Query, sources: &QuerySources<'_>) -> Result<QueryPage, Rejected> {
    let ingress = sources.run.read().and_then(ledger::ServerRead::ingress);
    let failure = sources.system.failure().or_else(|| {
        ingress
            .and_then(ledger::ServerIngress::recorder_stop)
            .map(|stop| crate::daemon::root_execution::Failure::Recorder(stop.reason().clone()))
    });
    let live = if sources.bound.is_none() && failure.is_none() {
        sources.run.publication().map(|publication| {
            let revision = sources
                .system
                .standing()
                .filter(|owner| !owner.pipeline.fatal_end().ended())
                .and_then(|_| publication.applied.revision());
            (publication.state.as_ref(), revision)
        })
    } else {
        None
    };
    let view = sources
        .system
        .read_view()
        .map_err(|error| rejection(RejectionReason::Unresolved, &String::from(error)))?
        .or_else(|| sources.run.read().map(|server| server.view().clone()));
    let stream = sources
        .system
        .stream()
        .or_else(|| sources.run.read().map(ledger::ServerRead::stream));
    let mut result = page(
        crate::daemon::daemon_health::health_page_within(
            &engine::state_journal::state_journal_path(sources.state_directory),
            view.as_ref(),
            stream,
            live,
            failure,
            sources.bound.as_ref(),
            ingress
                .and_then(ledger::ServerIngress::journal_measure)
                .transpose()
                .map_err(|message| rejection(RejectionReason::Unresolved, &message))?,
        ),
        RejectionReason::Unresolved,
    )?;
    if let Value::Object(anchor) = result.anchor {
        let mut fields = anchor.into_map();
        fields.insert(
            "project".into(),
            Value::Bytes(sources.authoring.creation().project.to_vec()),
        );
        fields.insert(
            "execution".into(),
            crate::daemon::pipeline_roots::execution_value(sources.system),
        );
        result.anchor = Value::Object(circular_core::ObjectValue::from_map(fields));
    }
    Ok(result)
}

pub(crate) fn daemon_health(
    _: Query,
    sources: &crate::daemon::session::DaemonHands,
) -> Result<QueryPage, Rejected> {
    Ok(crate::daemon::daemon_health::daemon_page(
        &sources.config_defaults,
    ))
}
pub(crate) fn agent_terminals(
    _: Query,
    sources: &crate::daemon::session::DaemonHands,
) -> Result<QueryPage, Rejected> {
    use circular_protocol::agent_terminal_payload::{AgentTerminalRow, agent_terminal_row_value};
    let mut saved =
        crate::daemon::environment::configured_agent_terminals(sources.settings.directory())
            .map_err(|error| rejection(RejectionReason::Unresolved, &error))?;
    saved.sort_by(|left, right| left.name.cmp(&right.name));
    let items = saved
        .into_iter()
        .map(|binding| {
            agent_terminal_row_value(&AgentTerminalRow {
                name: binding.name.as_str().to_owned(),
                program: binding.program.as_path().to_string_lossy().into_owned(),
                settings: binding.settings,
                egress: binding
                    .egress
                    .iter()
                    .map(|entry| entry.as_str().to_owned())
                    .collect(),
            })
        })
        .collect::<Vec<_>>();
    Ok(complete(Value::Array(items.clone()), items))
}

pub(crate) fn daemon_harnesses(
    query: Query,
    sources: &crate::daemon::session::DaemonHands,
) -> Result<Prepared<WireAsk>, Rejected> {
    let deadline = login_deadline(&query)?;
    let directory = sources.settings.directory();
    let config = crate::daemon::environment::configured_agent_harnesses(
        &sources.settings.harnesses,
        directory,
    )
    .map_err(|e| rejection(RejectionReason::Unresolved, &e))?;
    let harness_path = tokio::sync::watch::channel(config.harness_path.clone()).1;
    let mut saved = config.rows;
    saved.sort_by(|left, right| left.name().cmp(right.name()));
    let mut targets = LoginTargets::default();
    let logins = targets.for_rows(&saved, |binding| {
        binding.login_targets(directory, &harness_path)
    });
    let state_dir = directory.to_path_buf();
    targets.read(deadline, move |rows| {
        QueryResult::Page(daemon_harnesses_page(
            &saved,
            config.harness_path,
            &state_dir,
            |index| logins(rows, index),
        ))
    })
}

fn daemon_harnesses_page(
    saved: &[AgentHarnessBinding],
    harness_path: Option<String>,
    state_directory: &std::path::Path,
    mut logins: impl FnMut(usize) -> Vec<circular_protocol::agent_harness_payload::HarnessLogin>,
) -> QueryPage {
    let home = binding_home().ok();
    let items = saved
        .iter()
        .enumerate()
        .map(|(index, binding)| {
            let mut entries = vec![
                ("name", Value::string(binding.name())),
                ("saved", Value::string(binding.program().to_string_lossy())),
                (
                    "saved_settings",
                    Value::object(
                        binding
                            .authored_settings()
                            .iter()
                            .map(|(k, v)| (k.clone(), Value::String(v.clone()))),
                    )
                    .unwrap(),
                ),
                (
                    "saved_pool",
                    binding
                        .pool
                        .as_ref()
                        .map_or(Value::Null, |pool| pool.value()),
                ),
                (
                    "saved_login",
                    circular_protocol::agent_harness_payload::harness_logins_value(&logins(index)),
                ),
            ];
            let probed = match home.as_deref() {
                Some(home) => binding.declaration.probe_version(
                    binding.program(),
                    harness_path.as_deref(),
                    state_directory,
                    home,
                ),
                None => binding.declaration.version().map(|v| v.unknown()),
            };
            if let Some(version) = probed {
                entries.push(("version", version.value()));
            }
            Value::object(entries).unwrap()
        })
        .collect::<Vec<_>>();
    complete(
        Value::object([(
            "harness_path",
            harness_path.map_or(Value::Null, Value::String),
        )])
        .unwrap(),
        items,
    )
}
pub(crate) fn pipeline_roots(
    _: Query,
    sources: &crate::daemon::session::DaemonHands,
) -> Result<QueryPage, Rejected> {
    let items = sources
        .roots
        .rows()
        .map_err(|e| rejection(RejectionReason::Unresolved, &e))?;
    Ok(complete(Value::Null, items))
}

pub(crate) fn catalog(query: Query, sources: &QuerySources<'_>) -> Result<QueryPage, Rejected> {
    crate::daemon::query_catalog::admit_catalog(&query)?;
    page(
        crate::daemon::query_catalog::catalog_page(
            QueryCatalogState {
                target: circular_protocol::SessionTarget::Pipeline(
                    sources.authoring.creation().project,
                ),
                pipeline_available: sources.run.read().is_some(),
            },
            &sources.execution.authoring_bindings().harnesses,
        ),
        RejectionReason::Unresolved,
    )
}

pub(crate) fn actor_catalog(_: Query, sources: &QuerySources<'_>) -> Result<QueryPage, Rejected> {
    crate::authoring_read::catalog(sources.execution.authoring_bindings())
}

pub(crate) fn actor_create_inputs(
    _: Query,
    sources: &QuerySources<'_>,
) -> Result<QueryPage, Rejected> {
    page(
        actor_catalog::create_input_items(&sources.execution.authoring_bindings().harnesses)
            .map(|items| complete(actor_catalog::create_input_anchor(), items)),
        RejectionReason::Unresolved,
    )
}

pub(crate) fn actor_configuration_admission(
    query: Query,
    sources: &QuerySources<'_>,
) -> Result<QueryPage, Rejected> {
    actor_catalog::configuration_admission_page(
        query.args,
        sources.authoring,
        sources.execution.authoring_bindings(),
    )
}

pub(crate) fn actor_create_admission(
    query: Query,
    sources: &QuerySources<'_>,
) -> Result<QueryPage, Rejected> {
    actor_catalog::create_admission_page(
        query.args,
        sources.authoring,
        sources.execution.authoring_bindings(),
    )
}

pub(crate) fn authoring_edit_admission(
    query: Query,
    sources: &QuerySources<'_>,
) -> Result<QueryPage, Rejected> {
    crate::authoring_assembly::admission::edit_admission_page(
        query.args,
        sources.authoring,
        sources.execution.authoring_bindings(),
    )
}

pub(crate) fn authoring_actor_ports(
    query: Query,
    sources: &QuerySources<'_>,
) -> Result<QueryPage, Rejected> {
    crate::authoring_read::actor_ports(query.args, sources.authoring)
}

pub(crate) fn authoring_actor_access(
    query: Query,
    sources: &QuerySources<'_>,
) -> Result<QueryPage, Rejected> {
    page(
        (|| {
            let scope = authoring_snapshot_scope(query.args)?;
            let snapshot = sources
                .authoring
                .snapshot(scope.clone())
                .map_err(|rejection| rejection.to_string())?;
            let items = actor_access::authoring_access_items(
                sources.authoring.current(),
                sources.execution,
                &scope,
            )?;
            Ok(complete(
                current_revision_value(snapshot.authoring_revision.as_deref()),
                items,
            ))
        })(),
        RejectionReason::Malformed,
    )
}

pub(crate) fn unresolved_arrival(message: impl AsRef<str>) -> Rejected {
    rejection(RejectionReason::Unresolved, message.as_ref())
}

fn named_query_actor(value: &Value) -> Option<circular_plan::NamedActorId> {
    let key = circular_protocol::scope_identity::decode_plan_actor_key(value.clone()).ok()?;
    circular_runtime::product_identity::named_actor_from_wire(&key).ok()
}

pub(crate) fn actor_latest_received(
    query: Query,
    sources: &QuerySources<'_>,
) -> Result<Prepared<WireAsk>, Rejected> {
    let malformed = || {
        rejection(
            RejectionReason::Malformed,
            "actor.latest-received requires {actor}",
        )
    };
    let fields = query
        .args
        .as_object()
        .filter(|fields| fields.len() == 1)
        .ok_or_else(malformed)?;
    let actor = fields
        .get("actor")
        .and_then(named_query_actor)
        .ok_or_else(malformed)?;
    let owner = sources.system.standing().ok_or_else(stopped_kernel)?;
    Ok(owner.run.actor_latest_received(actor))
}

pub(crate) fn arrival_preprocess(
    query: Query,
    sources: &QuerySources<'_>,
) -> Result<Prepared<WireAsk>, Rejected> {
    let malformed = || {
        rejection(
            RejectionReason::Malformed,
            "arrival.preprocess requires {actor, index: UInt}",
        )
    };
    let Value::Object(fields) = query.args else {
        return Err(malformed());
    };
    let (Some(actor), Some(Value::UInt(index))) = (fields.get("actor"), fields.get("index")) else {
        return Err(malformed());
    };
    if fields.len() != 2 {
        return Err(malformed());
    }
    let actor = named_query_actor(actor).ok_or_else(malformed)?;
    let standing = sources
        .run
        .read()
        .ok_or_else(|| rejection(RejectionReason::Unresolved, "arrival not found"))?;
    let preprocess: ledger::Preprocess = standing
        .arrival_preprocess(&actor, *index)
        .map_err(|message| rejection(RejectionReason::Unresolved, &message))?;
    Ok(preprocess.page(|elements| complete(Value::Null, vec![elements])))
}

pub(crate) fn standing<'a>(sources: &QuerySources<'a>) -> Result<&'a ledger::ServerRead, Rejected> {
    sources
        .run
        .read()
        .ok_or_else(no_standing_pipeline_rejection)
}

pub(crate) fn pipelines(
    _: Query,
    sources: &QuerySources<'_>,
    standing: &ledger::ServerRead,
) -> Result<QueryPage, Rejected> {
    let publication = sources.published()?;
    let applied = publication
        .applied
        .revision()
        .ok_or_else(no_standing_pipeline_rejection)?;
    page(
        standing
            .standing_pipelines(publication, applied)
            .map(|(anchor, items)| complete(anchor, items)),
        RejectionReason::Unresolved,
    )
}

pub(crate) fn runtime_approvals(
    _: &Query,
    sources: &QuerySources<'_>,
) -> Result<ledger::projection::ProjectionSnapshot, Rejected> {
    let project = sources.authoring.creation().project;
    let Some(standing) = sources.run.read() else {
        let queue = engine::RuntimeApprovalQueue::recorded(
            &engine::state_journal::state_journal_path(sources.state_directory),
            sources.execution,
        );
        return snapshot(queue.snapshot().and_then(|snapshot| {
            approval::queue_snapshot(
                snapshot,
                ApprovalProducerAvailability::Available,
                project,
                &queue,
                sources.execution,
            )
        }));
    };
    snapshot(
        standing
            .approval_snapshot()
            .map_err(|error| format!("runtime approval snapshot failed: {error:?}"))
            .and_then(|snapshot| {
                approval::queue_snapshot(
                    snapshot,
                    ApprovalProducerAvailability::Available,
                    project,
                    standing
                        .approval_reader()
                        .ok_or("approval reader is unavailable")?,
                    sources.execution,
                )
            }),
    )
}

pub(crate) fn presentation(
    _: Query,
    _: &QuerySources<'_>,
    standing: &ledger::ServerRead,
) -> Result<QueryPage, Rejected> {
    page(
        standing.presentation().map(|value| {
            complete(
                Value::int(i64::try_from(standing.stream().get()).unwrap_or(i64::MAX)),
                vec![value],
            )
        }),
        RejectionReason::Malformed,
    )
}

pub(crate) fn rollup(
    query: Query,
    sources: &QuerySources<'_>,
    standing: &ledger::ServerRead,
) -> Result<QueryPage, Rejected> {
    page(
        standing.rollup_within(
            sources.published()?,
            query.since.as_ref(),
            sources.bound.as_ref(),
        ),
        RejectionReason::Malformed,
    )
}

fn unrecorded_stream(sources: &QuerySources<'_>) -> Result<u64, Rejected> {
    crate::daemon::run_control_store::state_stream(Some(sources.state_directory))
        .map(|stream| stream.get())
        .map_err(|message| rejection(RejectionReason::Unresolved, &message))
}

fn unrecorded_observation_page() -> ledger::projection::ProjectionSnapshot {
    ledger::projection::ProjectionSnapshot::recorded(Value::Null, Vec::new(), Vec::new())
}

fn snapshot(
    result: Result<ledger::projection::ProjectionSnapshot, String>,
) -> Result<ledger::projection::ProjectionSnapshot, Rejected> {
    result.map_err(|message| rejection(RejectionReason::Unresolved, &message))
}

pub(crate) fn dead_letters(
    _: &Query,
    sources: &QuerySources<'_>,
) -> Result<ledger::projection::ProjectionSnapshot, Rejected> {
    let Some(standing) = sources.run.read() else {
        return Ok(unrecorded_observation_page());
    };
    snapshot(standing.dead_letters_snapshot_within(sources.bound.as_ref()))
}

pub(crate) fn transitions(
    _: &Query,
    sources: &QuerySources<'_>,
) -> Result<ledger::projection::ProjectionSnapshot, Rejected> {
    let Some(standing) = sources.run.read() else {
        return Ok(unrecorded_observation_page());
    };
    snapshot(standing.transitions_snapshot_within(sources.bound.as_ref()))
}

pub(crate) fn actor_events(
    query: &Query,
    sources: &QuerySources<'_>,
) -> Result<ledger::projection::ProjectionSnapshot, Rejected> {
    let Some(standing) = sources.run.read() else {
        unrecorded_stream(sources)?;
        let cut = crate::daemon::replay::replay_wire_cut(
            sources.authoring.creation().project,
            &circular_runtime::LogCut::empty(),
        )
        .and_then(|cut| {
            cut.to_value()
                .map_err(|error| format!("query cut: {error:?}"))
        })
        .map_err(|message| rejection(RejectionReason::Unresolved, &message))?;
        let mut snapshot = ledger::projection::ProjectionSnapshot::recorded(
            Value::UInt(0),
            Vec::new(),
            Vec::new(),
        );
        snapshot.folded_from = query
            .since
            .as_ref()
            .is_some_and(|since| !since.components.is_empty())
            .then(|| cut.clone());
        snapshot.cut = Some(cut);
        return Ok(snapshot);
    };
    snapshot(standing.actor_events_within(
        sources.published()?,
        query.since.as_ref(),
        sources.bound.as_ref(),
    ))
}

pub(crate) fn actor_latest_emissions(
    query: &Query,
    sources: &QuerySources<'_>,
) -> Result<ledger::projection::ProjectionSnapshot, Rejected> {
    let Some(standing) = sources.run.read() else {
        return actor_events(query, sources);
    };
    snapshot(standing.actor_latest_emissions_within(sources.published()?, sources.bound.as_ref()))
}

pub(crate) fn arrival_scan(
    query: &Query,
    sources: &QuerySources<'_>,
) -> Result<ledger::projection::ProjectionSnapshot, Rejected> {
    let mount = query.args.as_str().ok_or_else(|| {
        rejection(
            RejectionReason::Malformed,
            "arrival.scan args must be a registered mount name",
        )
    })?;
    let Some(standing) = sources.run.read() else {
        return Err(rejection(
            RejectionReason::Unresolved,
            &format!("no mount named {mount:?} is registered"),
        ));
    };
    snapshot(standing.arrivals_within(
        sources.published()?,
        mount,
        query.since.as_ref(),
        sources.bound.as_ref(),
    ))
}

pub(crate) fn admit_records(query: &Query) -> Result<(), Rejected> {
    if let Some(since) = query
        .args
        .as_object()
        .and_then(|fields| fields.get("since"))
    {
        crate::daemon::subscription::records::read_cursor(since)
            .map_err(|message| rejection(RejectionReason::Malformed, &message))?;
    }
    Ok(())
}

pub(crate) fn read_observations(
    _: &Query,
    directory: &std::path::Path,
    _: &mut dyn FnMut() -> crate::daemon::subscription::records::Sources,
) -> Result<ledger::projection::ProjectionSnapshot, Rejected> {
    crate::daemon::restart_query::capture_snapshot(directory)
        .map_err(|message| rejection(RejectionReason::Unresolved, &message))
}

pub(crate) fn read_records(
    query: &Query,
    _: &std::path::Path,
    sources: &mut dyn FnMut() -> crate::daemon::subscription::records::Sources,
) -> Result<ledger::projection::ProjectionSnapshot, Rejected> {
    crate::daemon::subscription::records::FrozenRecords::capture(query.args.clone(), sources())
        .map_err(|error| error.reject(Partition::Query))
}

fn timeline_rejection(
    query: &Query,
    reason: &circular_protocol::timeline::TimelineArgsRejection,
) -> Rejected {
    rejection(
        RejectionReason::Malformed,
        &format!("{} arguments: {reason}", query.name),
    )
}

pub(crate) fn timeline_bins(
    query: Query,
    sources: &QuerySources<'_>,
) -> Result<QueryPage, Rejected> {
    let args = circular_protocol::timeline::TimelineBinsArgs::from_value(query.args.clone())
        .map_err(|reason| timeline_rejection(&query, &reason))?;
    let answer = match sources.run.read() {
        Some(standing) => standing
            .timeline_bins(sources.published()?, &args)
            .map_err(|message| rejection(RejectionReason::Unresolved, &message))?,
        None if args.actor.is_some() => {
            return Err(rejection(
                RejectionReason::Unresolved,
                "nothing has been recorded here, so there is no actor to filter by",
            ));
        }
        None => ledger::unrecorded_timeline_bins(&args)
            .map_err(|reason| timeline_rejection(&query, &reason))?,
    };
    Ok(complete(answer.to_value(), Vec::new()))
}

pub(crate) fn timeline_at(query: Query, sources: &QuerySources<'_>) -> Result<QueryPage, Rejected> {
    let args = circular_protocol::timeline::TimelineAtArgs::from_value(query.args.clone())
        .map_err(|reason| timeline_rejection(&query, &reason))?;
    let standing = sources.run.read().ok_or_else(|| {
        rejection(
            RejectionReason::Unresolved,
            "no revision has been recorded here, so there is no replay coordinate",
        )
    })?;
    let answer = standing
        .timeline_at(args.at_ms)
        .map_err(|message| rejection(RejectionReason::Unresolved, &message))?;
    let anchor = answer.to_value().map_err(|error| {
        rejection(
            RejectionReason::QueryResultEncodingFailed,
            &format!("timeline.at answer: {error:?}"),
        )
    })?;
    Ok(complete(anchor, Vec::new()))
}
