//! Keeps `contract_examples.json` true: every example must survive a round
//! trip unchanged, and every request and response must have one.

use std::collections::BTreeSet;

use fennio_core::{Error, ErrorCode, contract::*};
use serde_json::{Map, Value};

fn examples() -> Map<String, Value> {
    serde_json::from_str(include_str!("contract_examples.json")).unwrap()
}

macro_rules! round_trip {
    ($($name:ident)*) => {{
        let examples = examples();
        $(
            let example = &examples[stringify!($name)];
            let parsed: $name = serde_json::from_value(example.clone())
                .unwrap_or_else(|e| panic!("{}: {e}", stringify!($name)));
            assert_eq!(&serde_json::to_value(&parsed).unwrap(), example, stringify!($name));
        )*
        let checked: BTreeSet<_> = [$(stringify!($name)),*].into();
        let given: BTreeSet<_> = examples.keys().map(String::as_str).collect();
        assert_eq!(checked, given);
    }};
}

#[test]
fn examples_match_the_contract() {
    round_trip!(
        FindRequest FindResponse GrepRequest GrepResponse ViewRequest ViewResponse
        TreeRequest TreeResponse InfoRequest InfoResponse OutlineRequest OutlineResponse
        EditRequest WriteRequest ReplaceRequest ApplyRequest MkdirRequest CopyRequest
        MoveRequest RemoveRequest ChangeResponse HistoryRequest HistoryResponse UndoRequest
        ClearRequest ClearResponse CheckpointCreateRequest Checkpoint CheckpointListRequest
        CheckpointListResponse CheckpointDiffRequest CheckpointRestoreRequest
        CheckpointDiffResponse RunRequest RunResponse JobListRequest JobListResponse
        JobLogsRequest JobLogsResponse JobWaitRequest JobWaitResponse JobStopRequest
        JobStopResponse Error
    );
}

#[test]
fn unknown_fields_are_refused() {
    let request = serde_json::json!({ "path": "a", "edits": [], "expected_hash": "x" });
    let error = serde_json::from_value::<EditRequest>(request).unwrap_err();
    assert!(error.to_string().contains("expected_hash"));
}

#[test]
fn error_codes_are_stable() {
    let names: Vec<_> = ErrorCode::ALL
        .iter()
        .map(|c| serde_json::to_value(c).unwrap())
        .collect();
    assert_eq!(names.first().unwrap(), "invalid_input");
    assert_eq!(
        names.len(),
        names
            .iter()
            .map(Value::to_string)
            .collect::<BTreeSet<_>>()
            .len()
    );
}
