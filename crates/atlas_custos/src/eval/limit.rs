//! The creator limit: an API key never exceeds the V2 authority of its
//! creator, evaluated as a user on the same request.

use crate::eval::EvalError;
use crate::eval::batch::{BatchRequest, evaluate_batch};
use crate::eval::evaluator::{Decision, EvalRequest, Evaluated, EvaluationFacts, evaluate};
use crate::eval::model::Ceiling;
use crate::ids::PrincipalId;

/// The principal an actor is bounded by, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LimitingPrincipal {
    /// An active user principal; root does not limit.
    Active {
        principal: PrincipalId,
        is_root: bool,
    },
    /// Missing or deactivated: the credential holds nothing.
    Inactive,
}

/// One limiting principal together with its facts.
pub enum LimitingSide<'a> {
    Active {
        principal: PrincipalId,
        is_root: bool,
        facts: EvaluationFacts<'a>,
    },
    Inactive,
}

fn nothing() -> Evaluated {
    Evaluated {
        decision: Decision::NotFound,
        would_block: Vec::new(),
    }
}

/// Intersects two decisions of the same request: an allow needs both sides,
/// a `NotFound` on either side hides the target, and a deny on either side
/// denies it.
pub fn intersect_evaluated(primary: Evaluated, limiting: Evaluated) -> Evaluated {
    let decision = match (&primary.decision, &limiting.decision) {
        (Decision::Allowed, Decision::Allowed) => Decision::Allowed,
        (Decision::NotFound, _) | (_, Decision::NotFound) => Decision::NotFound,
        (Decision::Denied { because }, _) | (_, Decision::Denied { because }) => {
            Decision::Denied { because: *because }
        }
    };
    let would_block = if decision == Decision::NotFound {
        Vec::new()
    } else {
        let mut evidence = primary.would_block;
        for item in limiting.would_block {
            if !evidence.contains(&item) {
                evidence.push(item);
            }
        }
        evidence
    };

    Evaluated {
        decision,
        would_block,
    }
}

/// Evaluates `request` and intersects its decision with the limiting
/// principal's, when one is present.
pub fn evaluate_limited(
    request: &EvalRequest,
    facts: &EvaluationFacts<'_>,
    limit: Option<&LimitingSide<'_>>,
) -> Result<Evaluated, EvalError> {
    let primary = evaluate(request, facts)?;
    let Some(limit) = limit else {
        return Ok(primary);
    };

    match limit {
        LimitingSide::Inactive => Ok(intersect_evaluated(primary, nothing())),
        LimitingSide::Active {
            principal,
            is_root,
            facts: limit_facts,
        } => {
            let limit_request = EvalRequest {
                actor: *principal,
                is_root: *is_root,
                action: request.action.clone(),
                target: request.target.clone(),
                path: request.path.clone(),
                existence: request.existence,
                ceiling: Ceiling::Unrestricted,
                deny_mode: request.deny_mode,
            };
            let limited = evaluate(&limit_request, limit_facts)?;

            Ok(intersect_evaluated(primary, limited))
        }
    }
}

/// Evaluates each target of `request`, intersecting every decision with the
/// limiting principal's when one is present.
pub fn evaluate_batch_limited(
    request: &BatchRequest,
    facts: &EvaluationFacts<'_>,
    limit: Option<&LimitingSide<'_>>,
) -> Result<Vec<Result<Evaluated, EvalError>>, EvalError> {
    let primary = evaluate_batch(request, facts)?;
    let Some(limit) = limit else {
        return Ok(primary);
    };

    match limit {
        LimitingSide::Inactive => Ok(primary
            .into_iter()
            .map(|result| result.map(|evaluated| intersect_evaluated(evaluated, nothing())))
            .collect()),
        LimitingSide::Active {
            principal,
            is_root,
            facts: limit_facts,
        } => {
            let limit_request = BatchRequest {
                actor: *principal,
                is_root: *is_root,
                action: request.action.clone(),
                ceiling: Ceiling::Unrestricted,
                deny_mode: request.deny_mode,
                targets: request.targets.clone(),
            };
            let limited = evaluate_batch(&limit_request, limit_facts)?;

            Ok(primary
                .into_iter()
                .zip(limited)
                .map(|(primary, limited)| match (primary, limited) {
                    (Ok(primary), Ok(limited)) => Ok(intersect_evaluated(primary, limited)),
                    (Err(error), _) | (Ok(_), Err(error)) => Err(error),
                })
                .collect())
        }
    }
}
