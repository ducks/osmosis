use bridge_adapter_codex::approvals::{review, review_response};
use bridge_protocol::{ApprovalDecision, approvals::*};
use serde_json::json;
use std::collections::BTreeMap;
fn params() -> serde_json::Value {
    json!({"threadId":"thread","turnId":"turn","itemId":"item","isBlocking":true,"questions":[{"id":"approval","header":"Permission","question":"Allow this tool call?","options":[{"label":"Accept","description":"Once"},{"label":"Decline","description":"Reject"}]}]})
}
#[test]
fn native_questionnaire_preserves_exact_choices_and_request_identity() {
    let prompt = review("item/tool/requestUserInput", &json!(42), &params()).unwrap();
    let answer = ReviewResponse::Answers {
        answers: BTreeMap::from([("approval".into(), "Accept".into())]),
    };
    assert_eq!(
        review_response(&prompt, &answer).unwrap(),
        json!({"id":42,"result":{"answers":{"approval":{"answers":["Accept"]}}}})
    );
    assert!(
        review_response(
            &prompt,
            &ReviewResponse::Decision {
                decision: ApprovalDecision::AcceptOnce
            }
        )
        .is_err()
    );
    for answers in [
        BTreeMap::new(),
        BTreeMap::from([("approval".into(), "accept".into())]),
        BTreeMap::from([
            ("approval".into(), "Accept".into()),
            ("extra".into(), "Accept".into()),
        ]),
    ] {
        assert!(review_response(&prompt, &ReviewResponse::Answers { answers }).is_err());
    }
    let string_id = review("item/tool/requestUserInput", &json!("42"), &params()).unwrap();
    assert_ne!(string_id.request_key, prompt.request_key);
}
#[test]
fn unsupported_forms_cannot_become_generic_permission_grants() {
    for (key, value) in [
        ("isBlocking", json!(false)),
        ("autoResolutionMs", json!(1000)),
        ("questions", json!([])),
    ] {
        let mut p = params();
        p[key] = value;
        assert!(review("item/tool/requestUserInput", &json!(1), &p).is_err());
    }
    for (key, value) in [
        ("isSecret", json!(true)),
        ("isOther", json!(true)),
        ("options", json!(null)),
    ] {
        let mut p = params();
        p["questions"][0][key] = value;
        assert!(review("item/tool/requestUserInput", &json!(1), &p).is_err());
    }
    let mut p = params();
    p["questions"][0]["options"][1]["label"] = json!("Accept");
    assert!(review("item/tool/requestUserInput", &json!(1), &p).is_err());
    assert!(review("mcpServer/elicitation/request", &json!(1), &params()).is_err());
    assert!(review("item/tool/requestUserInput", &json!(null), &params()).is_err());
}
