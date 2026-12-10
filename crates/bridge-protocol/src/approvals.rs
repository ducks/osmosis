//! Native requests are untrusted review data, never authority or workspace grants.
use crate::{ApprovalDecision, BridgeError, validate_size};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReviewPrompt {
    pub request_key: String,
    pub native_session: String,
    pub native_turn: String,
    pub native_item: String,
    pub preview: String,
    pub form: ReviewForm,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReviewForm {
    Decisions { choices: Vec<ApprovalDecision> },
    Questions { questions: Vec<ReviewQuestion> },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReviewQuestion {
    pub id: String,
    pub header: String,
    pub question: String,
    pub options: Vec<ReviewOption>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReviewOption {
    pub label: String,
    pub description: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReviewResponse {
    Decision { decision: ApprovalDecision },
    Answers { answers: BTreeMap<String, String> },
}
impl ReviewPrompt {
    pub fn validate(&self) -> Result<(), BridgeError> {
        let bad = || BridgeError::invalid("Unsupported review form");
        validate_size(self, 64 * 1024)?;
        for value in [
            &self.request_key,
            &self.native_session,
            &self.native_turn,
            &self.native_item,
        ] {
            if value.is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
                return Err(bad());
            }
        }
        match &self.form {
            ReviewForm::Decisions { choices } => {
                if choices.is_empty()
                    || choices.len() > 3
                    || choices
                        .iter()
                        .enumerate()
                        .any(|(i, c)| choices[..i].contains(c))
                {
                    return Err(bad());
                }
            }
            ReviewForm::Questions { questions } => {
                let mut ids = BTreeSet::new();
                if questions.is_empty() || questions.len() > 3 {
                    return Err(bad());
                }
                for q in questions {
                    if q.id.is_empty()
                        || !ids.insert(&q.id)
                        || q.options.is_empty()
                        || q.options.len() > 16
                    {
                        return Err(bad());
                    }
                    let mut labels = BTreeSet::new();
                    for option in &q.options {
                        if option.label.is_empty() || !labels.insert(&option.label) {
                            return Err(bad());
                        }
                    }
                }
            }
        }
        Ok(())
    }
    pub fn validate_response(&self, response: &ReviewResponse) -> Result<(), BridgeError> {
        self.validate()?;
        let valid = match (&self.form, response) {
            (ReviewForm::Decisions { choices }, ReviewResponse::Decision { decision }) => {
                choices.contains(decision)
            }
            (ReviewForm::Questions { questions }, ReviewResponse::Answers { answers }) => {
                answers.len() == questions.len()
                    && questions.iter().all(|q| {
                        answers
                            .get(&q.id)
                            .is_some_and(|a| q.options.iter().any(|o| &o.label == a))
                    })
            }
            _ => false,
        };
        if valid {
            Ok(())
        } else {
            Err(BridgeError::invalid(
                "Response was not offered by the native request",
            ))
        }
    }
}
