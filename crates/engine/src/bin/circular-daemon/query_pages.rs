use crate::daemon::ledger::projection::ProjectionSnapshot;
use circular_core::{Boundary, Ceilings, Value};
use circular_protocol::Partition;
use circular_protocol::declaration_payload::{Query, QueryPage, QueryResult, Rejected, Terminal};
use circular_protocol::rejection_code::RejectionReason;

pub(crate) const DEFAULT_PAGE_LIMIT: std::num::NonZeroUsize = engine::PRODUCT_STORE_PAGE_MAXIMUM;

pub(crate) struct OpenProjectionQuery {
    pub(super) correlation: u32,
    name: String,
    args: Value,
    since: Option<circular_protocol::replay_payload::LogCut>,
    snapshot: ProjectionSnapshot,
    last: Option<Value>,
    emitted: usize,
}

impl OpenProjectionQuery {
    pub(super) fn anchor(&self) -> &Value {
        &self.snapshot.anchor
    }
}

pub(super) fn query_rejection(reason: RejectionReason, message: &str) -> QueryResult {
    QueryResult::Rejected(rejection(reason, message))
}

pub(super) fn rejection(reason: RejectionReason, message: &str) -> Rejected {
    reason.reject(Partition::Query, message)
}

pub(super) fn fit_page(
    items: impl IntoIterator<Item = Result<Value, Rejected>>,
    page_for: impl Fn(&[Value]) -> QueryPage,
) -> QueryResult {
    let ceilings = Ceilings::for_boundary(Boundary::Wire);
    let mut fitted = Vec::new();
    let mut bytes = 0;
    for item in items {
        let value = match item {
            Ok(value) => value,
            Err(rejected) => return QueryResult::Rejected(rejected),
        };
        let size = match circular_core::encode(&value, ceilings) {
            Ok(encoded) => encoded.len(),
            Err(error) if fitted.is_empty() => {
                return super::query_result_encoding_failed_with_reason(&error);
            }
            Err(_) => break,
        };
        if !fitted.is_empty() && bytes + size > ceilings.max_bytes() {
            break;
        }
        bytes += size;
        fitted.push(value);
    }
    let mut result = QueryResult::Page(page_for(&fitted));
    while result.encode(ceilings).is_err() && fitted.len() > 1 {
        fitted.pop();
        result = QueryResult::Page(page_for(&fitted));
    }
    if let Err(error) = result.encode(ceilings) {
        return super::query_result_encoding_failed_with_reason(&error);
    }
    result
}

pub(crate) fn projection_page(
    correlation: u32,
    query: &Query,
    open: &mut Vec<OpenProjectionQuery>,
    capture: impl FnOnce() -> Result<ProjectionSnapshot, Rejected>,
) -> QueryResult {
    let invalid = |message| query_rejection(RejectionReason::Malformed, message);
    let limit = match query
        .page
        .as_ref()
        .map(|page| usize::try_from(page.limit.get()))
        .transpose()
    {
        Ok(limit) => limit.unwrap_or(DEFAULT_PAGE_LIMIT.get()),
        Err(_) => return invalid("query page limit is too large for this process"),
    };
    let supplied = query.page.as_ref().and_then(|page| page.cursor.as_ref());
    let existing = open
        .iter()
        .position(|entry| entry.correlation == correlation);
    let mut captured = None;
    let entry = match (existing, supplied) {
        (None, None) => {
            let snapshot = match capture() {
                Ok(snapshot) => snapshot,
                Err(rejection) => return QueryResult::Rejected(rejection),
            };
            captured = Some(OpenProjectionQuery {
                correlation,
                name: query.name.clone(),
                args: query.args.clone(),
                since: query.since.clone(),
                snapshot,
                last: None,
                emitted: 0,
            });
            captured.as_mut().expect("captured query")
        }
        (Some(index), Some(cursor)) => {
            let entry = &mut open[index];
            if entry.name != query.name
                || entry.args != query.args
                || (query.since.is_some() && entry.since != query.since)
                || entry.last.as_ref() != Some(cursor)
            {
                return invalid(
                    "query cursor differs from the retained registration, arguments or immutable reference",
                );
            }
            entry
        }
        (Some(_), None) => return invalid("query restarted a live correlation without its cursor"),
        (None, Some(_)) => return invalid("query cursor has no retained immutable snapshot"),
    };
    let base = entry.emitted;
    if let Some(mut tail) = entry.snapshot.records_tail.take() {
        match tail.fill(&mut entry.snapshot.records, limit.saturating_add(1)) {
            Ok(false) => entry.snapshot.records_tail = Some(tail),
            Ok(true) => {}
            Err(rejection) => {
                if let Some(index) = existing {
                    open.remove(index);
                }
                return QueryResult::Rejected(rejection);
            }
        }
    }
    let cursor_for = |end: usize| {
        Value::object([
            ("anchor", entry.snapshot.anchor.clone()),
            ("domain", Value::String(entry.name.clone())),
            (
                "position",
                Value::bytes(entry.snapshot.records[end - 1].witness.clone()),
            ),
        ])
        .expect("canonical Cursor fields")
    };
    let maximum = limit.min(entry.snapshot.records.len());
    let items = entry.snapshot.records[..maximum].iter().map(|row| {
        row.value().map_err(|error| {
            crate::daemon::subscription::records::ReadFailure::from(error)
                .reject(circular_protocol::Partition::Query)
        })
    });
    let page_for = |items: &[Value]| {
        let end = items.len();
        QueryPage {
            cut: entry.snapshot.cut.clone(),
            folded_from: entry.snapshot.folded_from.clone(),
            anchor: entry.snapshot.anchor.clone(),
            items: items.to_vec(),
            reached: entry.snapshot.reached(base + end),
            terminal: if end < entry.snapshot.records.len() {
                Terminal::More(cursor_for(end))
            } else {
                Terminal::Complete
            },
        }
    };
    let result = fit_page(items, page_for);
    let QueryResult::Page(page) = &result else {
        if let Some(index) = existing {
            open.remove(index);
        }
        return result;
    };
    if let Terminal::More(cursor) = &page.terminal {
        let cursor = cursor.clone();
        let emitted = page.items.len();
        entry.last = Some(cursor);
        entry.snapshot.records.drain(..emitted);
        entry.emitted = base + emitted;
        if existing.is_none() {
            open.push(captured.expect("retained immutable query"));
        }
    } else if let Some(index) = existing {
        open.remove(index);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::ledger::projection::test_snapshot;
    use circular_protocol::declaration_payload::PageRequest;
    use std::num::NonZeroU64;

    fn request(name: &str, limit: u64, cursor: Option<Value>) -> Query {
        Query {
            lens: None,
            since: None,
            upto: None,
            name: name.into(),
            args: Value::Null,
            page: Some(PageRequest {
                limit: NonZeroU64::new(limit).unwrap(),
                cursor,
            }),
        }
    }
    fn row(index: u64, value: Value) -> Value {
        let tap = || {
            Value::object([("local", Value::string("tap")), ("scope", Value::array([]))]).unwrap()
        };
        Value::object([
            ("role", Value::string("request")),
            ("kind", Value::Int(2)),
            ("origin", Value::Null),
            (
                "at",
                Value::array([
                    Value::UInt(1),
                    Value::UInt(0),
                    tap(),
                    Value::UInt(index + 1),
                    Value::UInt(1),
                ]),
            ),
            ("causal_parents", Value::array([])),
            ("body", value),
            ("actor", tap()),
            ("index", Value::Int(i64::try_from(index).unwrap())),
            ("observed_at_ms", Value::Int(10)),
            ("port", Value::string("in")),
            ("result", Value::array([Value::UInt(1)])),
        ])
        .unwrap()
    }

    fn more(result: QueryResult) -> Value {
        let QueryResult::Page(QueryPage {
            terminal: Terminal::More(cursor),
            ..
        }) = result
        else {
            panic!("expected More")
        };
        cursor
    }

    #[test]
    fn both_projection_registrations_split_over_one_mib_without_loss_or_recapture() {
        for name in ["arrival.scan", "actor.events"] {
            let values: Vec<_> = (0..2301)
                .map(|n| Value::array(vec![Value::Int(n), Value::String("x".repeat(2048))]))
                .collect();
            for limit in [7, 2301] {
                let mut open = Vec::new();
                let mut cursor = None;
                let mut all = Vec::new();
                let mut calls = 0;
                let mut pages = 0;
                loop {
                    let query = request(name, limit, cursor.take());
                    let result = projection_page(55, &query, &mut open, || {
                        calls += 1;
                        assert_eq!(calls, 1);
                        Ok(test_snapshot(Value::Int(9), values.clone()))
                    });
                    assert!(
                        result
                            .encode(Ceilings::for_boundary(Boundary::Wire))
                            .is_ok()
                    );
                    let QueryResult::Page(page) = result else {
                        panic!("page")
                    };
                    assert_eq!(page.anchor, Value::Int(9));
                    assert!(!page.items.is_empty());
                    assert!(page.items.len() <= limit as usize);
                    pages += 1;
                    all.extend(page.items);
                    match page.terminal {
                        Terminal::More(next) => {
                            let fields = next.as_object().unwrap();
                            assert_eq!(fields.get("anchor"), Some(&Value::Int(9)));
                            assert_eq!(fields.get("domain"), Some(&Value::String(name.into())));
                            assert!(matches!(fields.get("position"), Some(Value::Bytes(_))));
                            cursor = Some(next);
                        }
                        Terminal::Complete => break,
                        other => panic!("{other:?}"),
                    }
                }
                assert!(pages >= 3);
                assert_eq!(
                    all,
                    values
                        .iter()
                        .cloned()
                        .enumerate()
                        .map(|(index, value)| row(index as u64, value))
                        .collect::<Vec<_>>()
                );
                assert!(open.is_empty());
            }
        }
    }

    #[test]
    fn cursor_rejects_other_registration_arguments_position_and_session_without_advancing() {
        let mut open = Vec::new();
        let cursor = more(projection_page(
            55,
            &request("arrival.scan", 1, None),
            &mut open,
            || {
                Ok(test_snapshot(
                    Value::Int(9),
                    vec![Value::Int(10), Value::Int(20)],
                ))
            },
        ));
        for variant in 0..7 {
            let mut wrong = request("arrival.scan", 1, Some(cursor.clone()));
            let correlation = if variant == 0 { 56 } else { 55 };
            match variant {
                1 => wrong.name = "actor.events".into(),
                2 => wrong.args = Value::String("another mount".into()),
                3 => wrong.page.as_mut().unwrap().cursor = Some(Value::Int(1)),
                4 => wrong.page = None,
                5 | 6 => {
                    let mut fields = cursor.as_object().unwrap().clone().into_map();
                    fields.insert(
                        if variant == 5 { "position" } else { "anchor" }.into(),
                        Value::Null,
                    );
                    wrong.page.as_mut().unwrap().cursor = Some(Value::object(fields).unwrap());
                }
                _ => (),
            }
            assert!(matches!(
                projection_page(correlation, &wrong, &mut open, || panic!("no recapture")),
                QueryResult::Rejected(_)
            ));
        }
        let QueryResult::Page(last) = projection_page(
            55,
            &request("arrival.scan", 1, Some(cursor)),
            &mut open,
            || panic!(),
        ) else {
            panic!()
        };
        assert_eq!(last.items, vec![row(1, Value::Int(20))]);
        assert_eq!(last.terminal, Terminal::Complete);
        assert!(open.is_empty());
    }

    #[test]
    fn absent_page_uses_byte_boundary_and_empty_snapshot_completes() {
        let mut open = Vec::new();
        let query = Query {
            lens: None,
            since: None,
            upto: None,
            name: "arrival.scan".into(),
            args: Value::Null,
            page: None,
        };
        let result = projection_page(55, &query, &mut open, || {
            Ok(test_snapshot(
                Value::Null,
                vec![Value::String("x".repeat(600_000)); 2],
            ))
        });
        let QueryResult::Page(page) = result else {
            panic!()
        };
        assert_eq!(page.items.len(), 1);
        assert!(matches!(page.terminal, Terminal::More(Value::Object(_))));
        let QueryResult::Page(empty) = projection_page(56, &query, &mut open, || {
            Ok(test_snapshot(Value::Null, vec![]))
        }) else {
            panic!()
        };
        assert!(empty.items.is_empty());
        assert_eq!(empty.terminal, Terminal::Complete);
    }
}
