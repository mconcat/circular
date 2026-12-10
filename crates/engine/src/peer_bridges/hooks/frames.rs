use super::*;
use serde_json::Value as Json;

fn wire<const N: usize>(fields: [(&str, Value); N]) -> Result<HarnessSessionEvent, EffectFailure> {
    HarnessSessionEvent::from_value(Value::object(fields).map_err(|_| invalid())?)
        .ok_or_else(invalid)
}

fn field<'a>(frame: &'a Json, path: &Option<String>) -> Option<&'a str> {
    frame.pointer(path.as_deref()?)?.as_str()
}

pub(super) fn failed_turn(
    events: &Events,
    session: &str,
    error: EffectFailure,
) -> Result<(), EffectFailure> {
    event(
        events,
        json!({"kind":"progress","turn":session,"part":"unsupported","text":error.kind_tag()}),
    )?;
    event(
        events,
        json!({"kind":"turn_stopped","session":session,"status":"failed","text":""}),
    )
}

impl Conversation {
    fn before_ready(&mut self, events: &Events, value: Json) -> Result<(), EffectFailure> {
        let event = fact(value)?;
        if self.ready_by.is_some() {
            self.early.push((event, None));
        } else {
            events.send(Ok(event)).map_err(|_| TERMINAL)?;
        }
        Ok(())
    }
    pub(super) fn receive(
        &mut self,
        decl: &Declaration,
        program: &mut Program,
        turn: &tools::Turn,
        frame: hook::Frame,
        pending: &mut hook::Pending,
        input: &mut InputState,
        events: &Events,
    ) -> Result<(), EffectFailure> {
        let hook::Frame {
            value,
            boundary,
            mut stream,
        } = frame;
        let raw = value?;
        for observation in self.signals.observations(&raw) {
            events.send(Ok(observation)).map_err(|_| TERMINAL)?;
        }
        if decl
            .inline
            .as_ref()
            .is_some_and(|json| !json.account.is_empty())
            && raw.pointer(&decl.event).is_none()
        {
            if let Err(failure) = hook::reply(&mut stream, "", 0) {
                hook::notice(events, failure)?;
            }
            return Ok(());
        }
        let name = raw
            .pointer(&decl.event)
            .and_then(Json::as_str)
            .ok_or_else(invalid)?;
        let rule = decl.rules.get(name).ok_or_else(invalid)?;
        let pass = |stream: &mut _| hook::reply(stream, &decl.pass, 0);
        if rule
            .when
            .as_ref()
            .is_some_and(|(path, equals)| raw.pointer(path) != Some(equals))
            || rule.kind == "observe"
        {
            return pass(&mut stream);
        }
        let session = field(&raw, &rule.session).ok_or_else(invalid)?;
        let identifies = matches!(rule.kind.as_str(), "session_started" | "prompt_submitted");
        match program.id.as_deref() {
            None if session.is_empty() => return Err(EffectFailure::HarnessRefused),
            None => {
                program.id = Some(session.to_owned());
                self.identity_confirmed = true;
            }
            Some(_) if !identifies => {}
            Some(id) if id == session => {
                program.accepted();
                self.identity_confirmed = true;
            }
            Some(_) if self.identity_confirmed => return Err(EffectFailure::HarnessRefused),
            Some(given) => {
                let given = given.to_owned();
                self.transcript = decl.follow_transcript(&self.home, session)?;
                self.before_ready(events, json!({"kind":"resume_refused","session":given}))?;
                program.id = Some(session.to_owned());
                program.accepted();
                self.identity_confirmed = true;
            }
        }
        match rule.kind.as_str() {
            "session_started" => {
                if matches!(decl.ready, Ready::SessionStart) && self.ready_by.take().is_some() {
                    event(events, json!({"kind":"session_opened","session":session}))?;
                    for (early, through) in self.early.drain(..) {
                        input.send(Ok(early), through, events)?;
                    }
                }
                let started = wire([
                    ("kind", Value::string("session_started")),
                    ("session", Value::string(session)),
                    (
                        "keys_through",
                        boundary.written_keys.map_or(Value::Null, Value::UInt),
                    ),
                ])?;
                if self.ready_by.is_some() {
                    self.early.push((started, Some(boundary.window_through)));
                } else {
                    input.send(Ok(started), Some(boundary.window_through), events)?;
                }
            }
            "prompt_submitted" => {
                let submission = input.claim_submission(boundary, pty::SubmissionUse::Turn);
                let late_start = input.is_late_start(submission.turn);
                self.interrupted_open = late_start;
                input.clear_ended_unstarted();
                if late_start {
                    self.before_ready(
                        events,
                        json!({"kind":"progress","turn":session,"part":"unsupported","text":name}),
                    )?;
                    self.submitting = false;
                    return hook::reply(&mut stream, &decl.pass, decl.late_prompt_exit);
                }
                let prompt = field(&raw, &rule.prompt).ok_or_else(invalid)?;
                let submitted = wire([
                    ("kind", Value::string("prompt_submitted")),
                    ("session", Value::string(session)),
                    ("prompt", Value::string(prompt)),
                    ("cause", submission.key.map_or(Value::Null, Value::UInt)),
                    ("ref", submission.turn.map_or(Value::Null, Value::UInt)),
                    (
                        "keys_through",
                        submission.keys_through.map_or(Value::Null, Value::UInt),
                    ),
                ])?;
                self.message = field(&raw, &rule.message)
                    .or_else(|| decl.prompt_id(&raw))
                    .map(str::to_owned);
                turn.open(session);
                self.submitting = false;
                let through = submission.window_through;
                if self.ready_by.is_some() {
                    self.early.push((submitted, through));
                } else {
                    input.send(Ok(submitted), through, events)?;
                }
                if submission.turn.is_none() {
                    pending.hold_prompt(stream);
                    return Ok(());
                }
            }
            "progress" | "permission" => {
                let tool = field(&raw, &rule.tool).ok_or_else(invalid)?;
                let mapped = decl.tools.get(tool);
                let action = mapped.map_or("tool", String::as_str);
                let turn_id = match &rule.turn {
                    Some(path) => raw
                        .pointer(path)
                        .and_then(Json::as_str)
                        .ok_or_else(invalid)?,
                    None => session,
                };
                let user_answers = decl.user_answers.iter().any(|name| name == tool);
                if rule.kind == "progress" {
                    let item = field(&raw, &rule.item).ok_or_else(invalid)?;
                    let answered = rule.phase.as_deref() == Some("end") && self.asking.remove(item);
                    let keys = if answered {
                        input.claim_submission(boundary, pty::SubmissionUse::Answer);
                        boundary.written_keys
                    } else {
                        None
                    };
                    let progress = Value::object(
                        [
                            ("kind", Value::string("progress")),
                            ("turn", Value::string(turn_id)),
                            ("part", Value::string(action)),
                            (
                                "phase",
                                Value::string(rule.phase.as_ref().ok_or_else(invalid)?),
                            ),
                            ("item", Value::string(item)),
                            ("text", Value::string(raw.to_string())),
                        ]
                        .into_iter()
                        .chain(keys.map(|n| ("keys_through", Value::UInt(n)))),
                    )
                    .map_err(|_| invalid())?;
                    input.send(
                        HarnessSessionEvent::from_value(progress).ok_or_else(invalid),
                        answered.then_some(boundary.window_through),
                        events,
                    )?;
                    if user_answers && rule.phase.as_deref() == Some("start") {
                        if input.is_clear(boundary) {
                            self.asking.insert(item.to_owned());
                        }
                        let questions = rule
                            .questions
                            .iter()
                            .find_map(|path| raw.pointer(path))
                            .unwrap_or(&Json::Null);
                        event(
                            events,
                            json!({"kind":"question","turn":turn_id,"request":item,"questions":questions.to_string()}),
                        )?;
                    }
                }
                if rule.kind == "permission" && user_answers {
                    event(
                        events,
                        json!({"kind":"progress","turn":turn_id,"part":"unsupported","text":name}),
                    )?;
                } else if rule.kind == "permission" || (rule.ask_mapped && mapped.is_some()) {
                    let request = if rule.request.as_deref() == Some("{uuid}") {
                        pty::uuid()?
                    } else {
                        field(&raw, &rule.request)
                            .or_else(|| field(&raw, &rule.item))
                            .ok_or_else(invalid)?
                            .to_owned()
                    };
                    let summary = field(&raw, &rule.summary)
                        .or_else(|| field(&raw, &rule.summary_fallback))
                        .unwrap_or(tool);
                    event(
                        events,
                        json!({"kind":"permission","request":request,"turn":turn_id,"action":action,"summary":summary,"detail":raw}),
                    )?;
                    pending.hold_permission(
                        request.into(),
                        stream,
                        turn_id.into(),
                        input.is_clear(boundary),
                    );
                    return Ok(());
                }
            }
            "notification" => {
                event(
                    events,
                    json!({"kind":"notification","reason":field(&raw,&rule.reason).ok_or_else(invalid)?}),
                )?;
            }
            "withdraw" => {
                let request = field(&raw, &rule.request).ok_or_else(invalid)?;
                if let Some((mut relay, turn, clear)) = pending.withdraw(request) {
                    hook::withdrawal(input, events, &turn, clear)?;
                    pass(&mut relay)?;
                }
            }
            "turn_stopped" => {
                let unmatched = if rule.reported_end {
                    self.interrupted_open || input.ended_unstarted.is_some()
                } else {
                    turn.id().as_deref() != Some(session)
                };
                if unmatched
                    || field(&raw, &rule.message)
                        .or_else(|| decl.prompt_id(&raw))
                        .zip(self.message.as_deref())
                        .is_some_and(|(reported, started)| reported != started)
                {
                    self.before_ready(
                        events,
                        json!({"kind":"progress","turn":session,"part":"unsupported","text":name}),
                    )?;
                    return pass(&mut stream);
                }
                let status = field(&raw, &rule.status)
                    .and_then(|s| rule.statuses.get(s))
                    .unwrap_or(&rule.fallback);
                if rule.reported_end {
                    let text = field(&raw, &rule.answer);
                    let mut end = json!({"kind":"turn_stopped","session":session});
                    if status == "completed" {
                        end["text"] = text.ok_or_else(invalid)?.into();
                    } else {
                        end["text"] = text.unwrap_or_default().into();
                        end["status"] = status.as_str().into();
                        if status == "failed"
                            && let Some(reason) = self.signals.failure_reason(&raw)
                        {
                            end["reason"] = reason.as_str().into();
                        }
                    }
                    turn.end()?;
                    event(events, end)?;
                    return pass(&mut stream);
                }
                let answer = if let Some(transcript) = &mut self.transcript {
                    transcript.answer(&raw)
                } else {
                    Ok(field(&raw, &rule.answer)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned))
                };
                let text = match (status.as_str(), answer) {
                    (_, Err(error)) => Err(error),
                    ("completed", Ok(Some(text))) => Ok(text),
                    ("completed", Ok(None)) | ("failed", _) => Err(EffectFailure::HarnessRefused),
                    _ => Ok(String::new()),
                };
                turn.end()?;
                match text {
                    Err(error) => failed_turn(events, session, error)?,
                    Ok(text) => event(
                        events,
                        json!({"kind":"turn_stopped","session":session,"status":status,"text":text}),
                    )?,
                }
            }
            _ => return Err(invalid()),
        }
        pass(&mut stream)
    }
}

