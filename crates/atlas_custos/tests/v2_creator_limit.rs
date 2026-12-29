//! Behavioral tests for the creator limit (V2-E7 S5A, S1-S5): V2 allows an
//! API key's action only when both the key principal and its creator, as a
//! user evaluated at that moment, allow it.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod support;

use atlas_core::ids::{ActionId, ResourcePath};
use atlas_custos::eval::{
    BatchRequest, BatchTarget, Ceiling, Decision, DenyCause, DenyMode, EvalRequest,
    EvaluationFacts, Existence, Grant, LimitingSide, VisibilityPredicate, evaluate_batch_limited,
    evaluate_limited, visibility_filter,
};
use atlas_custos::ids::PrincipalId;
use support::{Fixture, READ, UPDATE, action, deny, doc_path, grant, path_target, ref_target};

const WORKSPACE: &str = "acta::workspace::w1";
const DOC_OUTSIDE_FOLDER: &str = "acta::workspace::w1/document::d2";

fn request(actor: PrincipalId, action_id: ActionId, path: &str) -> EvalRequest {
    let path: ResourcePath = path.parse().unwrap();
    EvalRequest {
        actor,
        is_root: false,
        action: action_id,
        target: path.leaf_ref(),
        path: Some(path),
        existence: Existence::Exists,
        ceiling: Ceiling::Unrestricted,
        deny_mode: DenyMode::Enforced,
    }
}

fn active<'a>(
    creator: PrincipalId,
    is_root: bool,
    facts: &'a EvaluationFacts<'a>,
) -> LimitingSide<'a> {
    LimitingSide::Active {
        principal: creator,
        is_root,
        facts: *facts,
    }
}

#[test]
fn allow_needs_both_the_key_and_the_creator() {
    let key = Fixture::new();
    let creator = Fixture::new();
    let req = request(key.actor, action(READ), &doc_path().to_string());

    let only_key = [grant(key.alice.clone(), ref_target(support::DOC), &[READ])];
    let key_facts = key.facts(&only_key, &[]);
    let creator_facts = creator.facts(&[], &[]);
    assert_eq!(
        evaluate_limited(
            &req,
            &key_facts,
            Some(&active(creator.actor, false, &creator_facts)),
        )
        .unwrap()
        .decision,
        Decision::NotFound
    );

    let creator_grants = [grant(
        creator.alice.clone(),
        ref_target(support::DOC),
        &[READ],
    )];
    let creator_facts = creator.facts(&creator_grants, &[]);
    let key_facts = key.facts(&[], &[]);
    assert_eq!(
        evaluate_limited(
            &req,
            &key_facts,
            Some(&active(creator.actor, false, &creator_facts)),
        )
        .unwrap()
        .decision,
        Decision::NotFound
    );

    let key_facts = key.facts(&only_key, &[]);
    assert_eq!(
        evaluate_limited(
            &req,
            &key_facts,
            Some(&active(creator.actor, false, &creator_facts)),
        )
        .unwrap()
        .decision,
        Decision::Allowed
    );
}

#[test]
fn the_creators_narrower_grant_and_block_rules_win() {
    let key = Fixture::new();
    let creator = Fixture::new();
    let req = request(key.actor, action(READ), &doc_path().to_string());

    let key_grants = [grant(key.alice.clone(), ref_target(WORKSPACE), &[READ])];
    let creator_grants = [
        grant(creator.alice.clone(), ref_target(WORKSPACE), &[READ]),
        grant(
            creator.alice.clone(),
            ref_target("acta::folder::f1"),
            &[UPDATE],
        ),
    ];
    let key_facts = key.facts(&key_grants, &[]);
    let creator_facts = creator.facts(&creator_grants, &[]);

    assert_eq!(
        evaluate_limited(
            &req,
            &key_facts,
            Some(&active(creator.actor, false, &creator_facts)),
        )
        .unwrap()
        .decision,
        Decision::NotFound
    );

    let outside = request(key.actor, action(READ), DOC_OUTSIDE_FOLDER);
    assert_eq!(
        evaluate_limited(
            &outside,
            &key_facts,
            Some(&active(creator.actor, false, &creator_facts)),
        )
        .unwrap()
        .decision,
        Decision::Allowed
    );

    let creator_only_folder = [grant(
        creator.alice.clone(),
        ref_target("acta::folder::f1"),
        &[READ],
    )];
    let creator_facts = creator.facts(&creator_only_folder, &[]);
    assert_eq!(
        evaluate_limited(
            &req,
            &key_facts,
            Some(&active(creator.actor, false, &creator_facts)),
        )
        .unwrap()
        .decision,
        Decision::Allowed
    );
    assert_eq!(
        evaluate_limited(
            &outside,
            &key_facts,
            Some(&active(creator.actor, false, &creator_facts)),
        )
        .unwrap()
        .decision,
        Decision::NotFound
    );
}

#[test]
fn denies_on_the_creators_side_also_apply() {
    let key = Fixture::new();
    let creator = Fixture::new();
    let req = request(key.actor, action(READ), &doc_path().to_string());

    let key_grants = [grant(
        key.alice.clone(),
        ref_target(WORKSPACE),
        &[READ, UPDATE],
    )];
    let creator_grants = [grant(
        creator.alice.clone(),
        ref_target(WORKSPACE),
        &[READ, UPDATE],
    )];
    let denies = [deny(
        creator.alice.clone(),
        ref_target("acta::folder::f1"),
        &[READ],
    )];
    let key_facts = key.facts(&key_grants, &[]);
    let creator_facts = creator.facts(&creator_grants, &denies);

    assert_eq!(
        evaluate_limited(
            &req,
            &key_facts,
            Some(&active(creator.actor, false, &creator_facts)),
        )
        .unwrap()
        .decision,
        Decision::Denied {
            because: DenyCause::DenyRuleEnforced
        }
    );

    let creator_denies_all = [deny(
        creator.alice.clone(),
        ref_target(WORKSPACE),
        &[READ, UPDATE],
    )];
    let creator_facts = creator.facts(&creator_grants, &creator_denies_all);
    assert_eq!(
        evaluate_limited(
            &req,
            &key_facts,
            Some(&active(creator.actor, false, &creator_facts)),
        )
        .unwrap()
        .decision,
        Decision::NotFound
    );
}

#[test]
fn a_root_creator_does_not_limit() {
    let key = Fixture::new();
    let creator = Fixture::new();
    let key_grants = [grant(
        key.alice.clone(),
        ref_target(WORKSPACE),
        &[READ, UPDATE],
    )];
    let key_facts = key.facts(&key_grants, &[]);
    let creator_facts = creator.facts(&[], &[]);

    for (action_id, expected) in [
        (action(READ), Decision::Allowed),
        (
            action("acta::document::delete"),
            Decision::Denied {
                because: DenyCause::NotGranted,
            },
        ),
    ] {
        let req = request(key.actor, action_id, &doc_path().to_string());
        assert_eq!(
            evaluate_limited(
                &req,
                &key_facts,
                Some(&active(creator.actor, true, &creator_facts)),
            )
            .unwrap()
            .decision,
            expected
        );
    }

    let no_key_grants: [Grant; 0] = [];
    let key_facts = key.facts(&no_key_grants, &[]);
    let req = request(key.actor, action(READ), &doc_path().to_string());
    assert_eq!(
        evaluate_limited(
            &req,
            &key_facts,
            Some(&active(creator.actor, true, &creator_facts)),
        )
        .unwrap()
        .decision,
        Decision::NotFound
    );
}

#[test]
fn an_inactive_creator_gives_nothing() {
    let key = Fixture::new();
    let key_grants = [grant(
        key.alice.clone(),
        ref_target(WORKSPACE),
        &[READ, UPDATE],
    )];
    let key_facts = key.facts(&key_grants, &[]);
    let req = request(key.actor, action(READ), &doc_path().to_string());

    assert_eq!(
        evaluate_limited(&req, &key_facts, Some(&LimitingSide::Inactive))
            .unwrap()
            .decision,
        Decision::NotFound
    );

    let req = request(
        key.actor,
        action("acta::document::delete"),
        &doc_path().to_string(),
    );
    assert_eq!(
        evaluate_limited(&req, &key_facts, Some(&LimitingSide::Inactive))
            .unwrap()
            .decision,
        Decision::NotFound
    );
}

#[test]
fn a_batch_intersects_every_target_with_the_creator() {
    let key = Fixture::new();
    let creator = Fixture::new();
    let key_grants = [grant(key.alice.clone(), ref_target(WORKSPACE), &[READ])];
    let creator_grants = [grant(
        creator.alice.clone(),
        ref_target("acta::folder::f1"),
        &[READ],
    )];
    let key_facts = key.facts(&key_grants, &[]);
    let creator_facts = creator.facts(&creator_grants, &[]);
    let targets = vec![
        BatchTarget {
            target: support::DOC.parse().unwrap(),
            path: Some(doc_path()),
            existence: Existence::Exists,
        },
        BatchTarget {
            target: "acta::document::d2".parse().unwrap(),
            path: Some(DOC_OUTSIDE_FOLDER.parse().unwrap()),
            existence: Existence::Exists,
        },
    ];
    let batch = BatchRequest {
        actor: key.actor,
        is_root: false,
        action: action(READ),
        ceiling: Ceiling::Unrestricted,
        deny_mode: DenyMode::Enforced,
        targets,
    };

    let decisions: Vec<Decision> = evaluate_batch_limited(
        &batch,
        &key_facts,
        Some(&active(creator.actor, false, &creator_facts)),
    )
    .unwrap()
    .into_iter()
    .map(|result| result.unwrap().decision)
    .collect();

    assert_eq!(decisions, [Decision::Allowed, Decision::NotFound]);
}

#[test]
fn the_visibility_conjunction_permits_exactly_what_both_evaluations_allow() {
    let key = Fixture::new();
    let creator = Fixture::new();
    let key_grants = [grant(key.alice.clone(), ref_target(WORKSPACE), &[READ])];
    let creator_grants = [grant(
        creator.alice.clone(),
        ref_target("acta::folder::f1"),
        &[READ],
    )];
    let key_facts = key.facts(&key_grants, &[]);
    let creator_facts = creator.facts(&creator_grants, &[]);
    let read = action(READ);

    let key_predicate = visibility_filter(
        key.actor,
        false,
        "document",
        &read,
        &Ceiling::Unrestricted,
        DenyMode::Enforced,
        &key_facts,
    )
    .unwrap();
    let creator_predicate = visibility_filter(
        creator.actor,
        false,
        "document",
        &read,
        &Ceiling::Unrestricted,
        DenyMode::Enforced,
        &creator_facts,
    )
    .unwrap();
    let combined = key_predicate.conjoin(creator_predicate);
    assert!(matches!(combined, VisibilityPredicate::And(_, _)));

    for raw in [
        doc_path().to_string(),
        DOC_OUTSIDE_FOLDER.to_string(),
        "acta::workspace::w2/document::d9".to_string(),
    ] {
        let path: ResourcePath = raw.parse().unwrap();
        let req = request(key.actor, read.clone(), &raw);
        let allowed = matches!(
            evaluate_limited(
                &req,
                &key_facts,
                Some(&active(creator.actor, false, &creator_facts)),
            )
            .unwrap()
            .decision,
            Decision::Allowed
        );
        assert_eq!(combined.permits(&path), allowed, "{raw}");
    }

    let rules = VisibilityPredicate::Rules {
        grants: vec![{
            use atlas_custos::eval::{RuleEffect, VisibilityRule};
            VisibilityRule {
                target: path_target("acta::workspace::w1/folder::f1"),
                effect: RuleEffect::Allow,
            }
        }],
        denies: Vec::new(),
    };
    assert_eq!(VisibilityPredicate::All.conjoin(rules.clone()), rules);
    assert_eq!(rules.clone().conjoin(VisibilityPredicate::All), rules);
    assert_eq!(rules.clone().conjoin(rules.clone()), rules);
    assert_eq!(
        VisibilityPredicate::Nothing.conjoin(rules),
        VisibilityPredicate::Nothing
    );
}

#[test]
fn disjoint_actions_between_key_and_creator_answer_not_found() {
    let key = Fixture::new();
    let creator = Fixture::new();
    let req = request(key.actor, action(READ), &doc_path().to_string());

    // The key can update the document, the creator can only read it: neither
    // holds an action on the target's kind in common.
    let key_grants = [grant(
        key.alice.clone(),
        ref_target(support::DOC),
        &[UPDATE],
    )];
    let creator_grants = [grant(
        creator.alice.clone(),
        ref_target(support::DOC),
        &[READ],
    )];
    let key_facts = key.facts(&key_grants, &[]);
    let creator_facts = creator.facts(&creator_grants, &[]);
    assert_eq!(
        evaluate_limited(
            &req,
            &key_facts,
            Some(&active(creator.actor, false, &creator_facts)),
        )
        .unwrap()
        .decision,
        Decision::NotFound
    );

    // And the other direction: the key reads, the creator only updates.
    let key_facts = key.facts(&creator_grants, &[]);
    let creator_facts = creator.facts(&key_grants, &[]);
    assert_eq!(
        evaluate_limited(
            &req,
            &key_facts,
            Some(&active(creator.actor, false, &creator_facts)),
        )
        .unwrap()
        .decision,
        Decision::NotFound
    );
}

#[test]
fn a_jointly_held_other_action_denies_instead_of_hiding() {
    let key = Fixture::new();
    let creator = Fixture::new();
    let req = request(key.actor, action(READ), &doc_path().to_string());

    let key_grants = [grant(
        key.alice.clone(),
        ref_target(support::DOC),
        &[READ, UPDATE],
    )];
    let creator_grants = [grant(
        creator.alice.clone(),
        ref_target(support::DOC),
        &[UPDATE],
    )];
    let key_facts = key.facts(&key_grants, &[]);
    let creator_facts = creator.facts(&creator_grants, &[]);

    assert_eq!(
        evaluate_limited(
            &req,
            &key_facts,
            Some(&active(creator.actor, false, &creator_facts)),
        )
        .unwrap()
        .decision,
        Decision::Denied {
            because: DenyCause::NotGranted
        }
    );
}

#[test]
fn batch_reports_disjoint_targets_as_not_found() {
    let key = Fixture::new();
    let creator = Fixture::new();
    let key_grants = [grant(
        key.alice.clone(),
        ref_target(support::DOC),
        &[UPDATE],
    )];
    let creator_grants = [grant(
        creator.alice.clone(),
        ref_target(support::DOC),
        &[READ],
    )];
    let key_facts = key.facts(&key_grants, &[]);
    let creator_facts = creator.facts(&creator_grants, &[]);
    let batch = BatchRequest {
        actor: key.actor,
        is_root: false,
        action: action(READ),
        ceiling: Ceiling::Unrestricted,
        deny_mode: DenyMode::Enforced,
        targets: vec![BatchTarget {
            target: support::DOC.parse().unwrap(),
            path: Some(doc_path()),
            existence: Existence::Exists,
        }],
    };

    let decisions: Vec<Decision> = evaluate_batch_limited(
        &batch,
        &key_facts,
        Some(&active(creator.actor, false, &creator_facts)),
    )
    .unwrap()
    .into_iter()
    .map(|result| result.unwrap().decision)
    .collect();

    assert_eq!(decisions, [Decision::NotFound]);
}

#[test]
fn audit_evidence_is_emptied_only_when_the_intersection_hides_the_target() {
    let key = Fixture::new();
    let creator = Fixture::new();
    let mut req = request(key.actor, action(READ), &doc_path().to_string());
    req.deny_mode = DenyMode::Audit;

    // Disjoint actions: the target is hidden and hidden outcomes carry no
    // evidence.
    let key_grants = [grant(key.alice.clone(), ref_target(support::DOC), &[READ])];
    let creator_grants = [grant(
        creator.alice.clone(),
        ref_target(support::DOC),
        &[UPDATE],
    )];
    let key_denies = [deny(key.alice.clone(), ref_target(support::DOC), &[READ])];
    let key_facts = key.facts(&key_grants, &key_denies);
    let creator_facts = creator.facts(&creator_grants, &[]);
    let disjoint = evaluate_limited(
        &req,
        &key_facts,
        Some(&active(creator.actor, false, &creator_facts)),
    )
    .unwrap();
    assert_eq!(disjoint.decision, Decision::NotFound);
    assert!(disjoint.would_block.is_empty());

    // A jointly held other action keeps the target visible as denied, with
    // the audit evidence intact.
    let key_grants = [grant(
        key.alice.clone(),
        ref_target(support::DOC),
        &[READ, UPDATE],
    )];
    let limited_grants = [grant(
        creator.alice.clone(),
        ref_target(support::DOC),
        &[UPDATE],
    )];
    let key_facts = key.facts(&key_grants, &key_denies);
    let creator_facts = creator.facts(&limited_grants, &[]);
    let visible = evaluate_limited(
        &req,
        &key_facts,
        Some(&active(creator.actor, false, &creator_facts)),
    )
    .unwrap();
    assert_eq!(
        visible.decision,
        Decision::Denied {
            because: DenyCause::NotGranted
        }
    );
    assert!(!visible.would_block.is_empty());
}

#[test]
fn the_visibility_conjunction_permits_nothing_when_no_action_is_jointly_held() {
    let key = Fixture::new();
    let creator = Fixture::new();
    let key_grants = [grant(key.alice.clone(), ref_target(support::DOC), &[READ])];
    let creator_grants = [grant(
        creator.alice.clone(),
        ref_target(support::DOC),
        &[UPDATE],
    )];
    let key_facts = key.facts(&key_grants, &[]);
    let creator_facts = creator.facts(&creator_grants, &[]);
    let read = action(READ);

    let key_predicate = visibility_filter(
        key.actor,
        false,
        "document",
        &read,
        &Ceiling::Unrestricted,
        DenyMode::Enforced,
        &key_facts,
    )
    .unwrap();
    let creator_predicate = visibility_filter(
        creator.actor,
        false,
        "document",
        &read,
        &Ceiling::Unrestricted,
        DenyMode::Enforced,
        &creator_facts,
    )
    .unwrap();
    let combined = key_predicate.conjoin(creator_predicate);
    let path: ResourcePath = doc_path();
    assert!(!combined.permits(&path));
    let req = request(key.actor, read, &doc_path().to_string());
    assert_eq!(
        evaluate_limited(
            &req,
            &key_facts,
            Some(&active(creator.actor, false, &creator_facts)),
        )
        .unwrap()
        .decision,
        Decision::NotFound
    );
}
