use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{json, Value};
use tipple_config::Permission;
use tipple_sandbox::policy::decision_label;
use tipple_sandbox::{
    ActionKind, Decision, PermissionPolicy, PolicyEvaluation, PolicyRule, Sandbox,
};

use crate::{Output, PolicyAction, PolicyArgs};

pub fn policy_command(args: PolicyArgs, cwd: Option<PathBuf>) -> Output {
    let config = match tipple_config::load() {
        Ok(config) => config,
        Err(err) => return Output::error(format!("tipple: {err}")),
    };
    match args.action.unwrap_or(PolicyAction::Rules { json: false }) {
        PolicyAction::Rules { json } => {
            rules_output(config.policy.preset.label(), &config.policy.rules, json)
        }
        PolicyAction::Check {
            action,
            target,
            json,
        } => {
            let Some(kind) = ActionKind::parse(&action) else {
                return Output::error(format!(
                    "tipple policy: unknown action `{action}` (use read, write, or exec)"
                ));
            };
            let target = target.join(" ");
            let root = cwd
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            let sandbox = Sandbox::from_config(&config, &root);
            let evaluation = sandbox.check_policy(kind, &target);
            let stdout = if json {
                render_check_json(&evaluation, &target)
            } else {
                render_check(&evaluation, &target)
            };
            Output {
                stdout,
                stderr: String::new(),
                code: if evaluation.is_denied() { 1 } else { 0 },
            }
        }
    }
}

fn rules_output(
    preset: &str,
    rules: &BTreeMap<String, BTreeMap<String, Permission>>,
    json_output: bool,
) -> Output {
    let policy = PermissionPolicy::from_config(rules);
    if json_output {
        let payload = json!({
            "preset": preset,
            "rules": policy.rules().iter().map(rule_json).collect::<Vec<_>>(),
        });
        return Output::ok(format!("{payload}\n"));
    }
    let mut out = format!("preset: {preset}\n");
    if policy.is_empty() {
        out.push_str("no permission rules configured\n");
        return Output::ok(out);
    }
    out.push_str(&format!("rules: {}\n", policy.rules().len()));
    for rule in policy.rules() {
        out.push_str(&format!("{}\n", rule.label()));
    }
    Output::ok(out)
}

fn outcome_label(evaluation: &PolicyEvaluation) -> &'static str {
    match evaluation.decision {
        Some(Decision::Deny) => "blocked",
        Some(Decision::Ask) => "requires confirmation",
        Some(Decision::Allow) => "allowed",
        None => "no rule matched",
    }
}

fn render_check(evaluation: &PolicyEvaluation, target: &str) -> String {
    let mut out = format!(
        "action: {}\ntarget: {}\noutcome: {}\n",
        evaluation.action.label(),
        target,
        outcome_label(evaluation)
    );
    match evaluation.primary() {
        Some(rule) => out.push_str(&format!("rule: {}\n", rule.label())),
        None => out.push_str("rule: none\n"),
    }
    out.push_str(&format!("reason: {}\n", evaluation.reason));
    if evaluation.matched.len() > 1 {
        for rule in evaluation.matched.iter().skip(1) {
            out.push_str(&format!("also matched: {}\n", rule.label()));
        }
    }
    out
}

fn rule_json(rule: &PolicyRule) -> Value {
    json!({
        "action": rule.action.label(),
        "pattern": rule.pattern,
        "decision": decision_label(rule.decision),
    })
}

fn render_check_json(evaluation: &PolicyEvaluation, target: &str) -> String {
    let payload = json!({
        "action": evaluation.action.label(),
        "target": target,
        "outcome": outcome_label(evaluation),
        "decision": evaluation.decision.map(decision_label),
        "reason": evaluation.reason,
        "rule": evaluation.primary().map(rule_json),
        "matched": evaluation.matched.iter().map(rule_json).collect::<Vec<_>>(),
        "candidates": evaluation.candidates,
    });
    format!("{payload}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn evaluation(
        rules: Vec<PolicyRule>,
        action: ActionKind,
        candidates: &[&str],
    ) -> PolicyEvaluation {
        PermissionPolicy::from_rules(rules).evaluate(
            action,
            &candidates
                .iter()
                .map(|value| value.to_string())
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn check_output_explains_denied_and_unmatched_actions() {
        let denied = evaluation(
            vec![
                PolicyRule::new(ActionKind::Read, "**/.env*", Permission::Deny),
                PolicyRule::new(ActionKind::Read, "**/*", Permission::Allow),
            ],
            ActionKind::Read,
            &[".env"],
        );
        let rendered = render_check(&denied, ".env");
        assert!(rendered.contains("action: read"));
        assert!(rendered.contains("target: .env"));
        assert!(rendered.contains("outcome: blocked"));
        assert!(rendered.contains("rule: read \"**/.env*\" -> deny"));
        assert!(rendered.contains("reason: blocked by policy rule"));
        assert!(rendered.contains("also matched: read \"**/*\" -> allow"));
        let payload: Value = serde_json::from_str(&render_check_json(&denied, ".env")).unwrap();
        assert_eq!(payload["outcome"], "blocked");
        assert_eq!(payload["decision"], "deny");
        assert_eq!(payload["rule"]["pattern"], "**/.env*");
        assert_eq!(payload["matched"].as_array().unwrap().len(), 2);
        assert_eq!(payload["candidates"][0], ".env");

        let unmatched = evaluation(Vec::new(), ActionKind::Exec, &["ls -la"]);
        let rendered = render_check(&unmatched, "ls -la");
        assert!(rendered.contains("outcome: no rule matched"));
        assert!(rendered.contains("rule: none"));
        assert!(rendered.contains("reason: no exec policy rule matched"));
    }

    #[test]
    fn rules_output_lists_labels_and_json() {
        let mut rules = BTreeMap::new();
        rules.insert(
            "exec".to_string(),
            BTreeMap::from([("git push *".to_string(), Permission::Deny)]),
        );
        rules.insert(
            "read".to_string(),
            BTreeMap::from([("**/.env*".to_string(), Permission::Deny)]),
        );
        let text = rules_output("balanced", &rules, false);
        assert_eq!(text.code, 0);
        assert!(text.stdout.contains("preset: balanced"));
        assert!(text.stdout.contains("rules: 2"));
        assert!(text.stdout.contains("read \"**/.env*\" -> deny"));
        assert!(text.stdout.contains("exec \"git push *\" -> deny"));
        let payload: Value =
            serde_json::from_str(&rules_output("strict", &rules, true).stdout).unwrap();
        assert_eq!(payload["preset"], "strict");
        assert_eq!(payload["rules"].as_array().unwrap().len(), 2);
        let empty = rules_output("balanced", &BTreeMap::new(), false);
        assert!(empty.stdout.contains("no permission rules configured"));
    }
}
