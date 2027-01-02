use glob::Pattern;

use crate::policy_rules::{PolicyAction, PolicyDecision, PolicyEvaluation, PolicyRule};

#[derive(Debug, Clone, Default)]
pub struct ShellAllowlist {
    mode: bool,
    entries: Vec<String>,
}

impl ShellAllowlist {
    pub fn new(mode: bool, entries: &[String]) -> Self {
        Self {
            mode,
            entries: entries
                .iter()
                .map(|entry| entry.trim().to_string())
                .filter(|entry| !entry.is_empty())
                .collect(),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.mode
    }

    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    pub fn evaluate(&self, command: &str) -> PolicyEvaluation {
        let target = command.trim().to_string();
        if !self.mode {
            return PolicyEvaluation {
                action: PolicyAction::Exec,
                target,
                decision: None,
                rule: None,
                matching: Vec::new(),
                explanation: "shell allowlist mode is off".to_string(),
            };
        }
        let segments = match parse_command(&target) {
            Ok(segments) => segments,
            Err(reason) => return self.ask(&target, reason),
        };
        if segments.is_empty() {
            return self.ask(&target, "empty command".to_string());
        }
        let mut matched: Vec<(String, String)> = Vec::new();
        for segment in &segments {
            match self.match_segment(segment) {
                Ok(entries) => {
                    for entry in entries {
                        matched.push((entry, segment.clone()));
                    }
                }
                Err(reason) => return self.ask(&target, reason),
            }
        }
        let mut unique: Vec<String> = Vec::new();
        for (entry, _) in &matched {
            if !unique.iter().any(|existing| existing == entry) {
                unique.push(entry.clone());
            }
        }
        let first = unique.first().cloned().unwrap_or_default();
        let rule = PolicyRule {
            name: Some(format!("shell allowlist `{first}`")),
            action: PolicyAction::Exec,
            pattern: first.clone(),
            decision: PolicyDecision::Allow,
            reason: Some("matched shell allowlist".to_string()),
        };
        let explanation = if unique.len() == 1 {
            format!("allow exec `{target}`: matches shell allowlist entry `{first}`")
        } else {
            format!(
                "allow exec `{target}`: every segment matches shell allowlist entries ({})",
                unique.join(", ")
            )
        };
        PolicyEvaluation {
            action: PolicyAction::Exec,
            target,
            decision: Some(PolicyDecision::Allow),
            rule: Some(rule),
            matching: unique,
            explanation,
        }
    }

    fn ask(&self, target: &str, reason: String) -> PolicyEvaluation {
        PolicyEvaluation {
            action: PolicyAction::Exec,
            target: target.to_string(),
            decision: Some(PolicyDecision::Ask),
            rule: None,
            matching: Vec::new(),
            explanation: format!("ask exec `{target}`: shell allowlist is on and {reason}"),
        }
    }

    fn match_segment(&self, segment: &str) -> Result<Vec<String>, String> {
        let Some(tokenized) = tokenize(segment) else {
            return Err(format!("`{segment}` could not be parsed"));
        };
        let mut tokens = strip_env_assignments(tokenized);
        loop {
            match unwrap_wrapper(&tokens) {
                Wrapper::NotWrapper => break,
                Wrapper::AlwaysAsk => return Err(format!("`{segment}` requires approval")),
                Wrapper::Inner(inner) => {
                    tokens = strip_env_assignments(inner);
                    if tokens.is_empty() {
                        return Err(format!("`{segment}` did not match any entry"));
                    }
                }
            }
        }
        if tokens.is_empty() {
            return Err(format!("`{segment}` did not match any entry"));
        }
        if tokens.iter().any(|token| has_parent_component(token)) {
            return Err(format!("`{segment}` traverses a parent directory"));
        }
        if let Some(inner) = nested_shell_command(&tokens)? {
            let inner_segments = parse_command(&inner)?;
            if inner_segments.is_empty() {
                return Err("nested shell command is empty".to_string());
            }
            let mut entries = Vec::new();
            for inner_segment in &inner_segments {
                entries.extend(self.match_segment(inner_segment)?);
            }
            return Ok(entries);
        }
        let joined = tokens.join(" ");
        for entry in &self.entries {
            if contains_glob(entry) {
                if let Ok(compiled) = Pattern::new(entry) {
                    if compiled.matches(&joined) {
                        return Ok(vec![entry.clone()]);
                    }
                }
                continue;
            }
            let Some(entry_tokens) = tokenize(entry) else {
                continue;
            };
            if entry_tokens.is_empty() || entry_tokens.len() > tokens.len() {
                continue;
            }
            if entry_tokens
                .iter()
                .zip(tokens.iter())
                .all(|(entry, token)| entry == token)
            {
                return Ok(vec![entry.clone()]);
            }
        }
        Err(format!("`{segment}` did not match any entry"))
    }
}

fn is_shell_boundary(ch: char) -> bool {
    matches!(ch, ';' | '|' | '&' | ')' | '(' | '`' | '\n')
}

fn contains_glob(entry: &str) -> bool {
    entry
        .chars()
        .any(|character| matches!(character, '*' | '?' | '[' | ']'))
}

enum Wrapper {
    NotWrapper,
    AlwaysAsk,
    Inner(Vec<String>),
}

fn wrapper_takes_value(program: &str, option: &str) -> bool {
    match program {
        "timeout" => matches!(option, "-s" | "-k" | "--signal" | "--kill-after"),
        "nice" => option == "-n",
        "stdbuf" => matches!(option, "-i" | "-o" | "-e"),
        "env" => matches!(option, "-u" | "-C" | "--unset" | "--chdir" | "-S"),
        "time" => matches!(option, "-f" | "-o" | "--format" | "--output"),
        _ => false,
    }
}

fn unwrap_wrapper(tokens: &[String]) -> Wrapper {
    let Some(first) = tokens.first() else {
        return Wrapper::NotWrapper;
    };
    let program = first.rsplit('/').next().unwrap_or(first);
    if program == "xargs" {
        return Wrapper::AlwaysAsk;
    }
    if !matches!(
        program,
        "env" | "nice" | "nohup" | "timeout" | "stdbuf" | "time" | "command" | "exec" | "busybox"
    ) {
        return Wrapper::NotWrapper;
    }
    let mut index = 1;
    while index < tokens.len() {
        let token = tokens[index].as_str();
        if token == "--" {
            index += 1;
            break;
        }
        if token.starts_with('-') && token.len() > 1 {
            index += if wrapper_takes_value(program, token) {
                2
            } else {
                1
            };
            continue;
        }
        if program == "env" && is_env_assignment(token) {
            index += 1;
            continue;
        }
        break;
    }
    if program == "timeout" && index < tokens.len() && !tokens[index].starts_with('-') {
        index += 1;
    }
    if index >= tokens.len() {
        return Wrapper::AlwaysAsk;
    }
    Wrapper::Inner(tokens[index..].to_vec())
}

fn nested_shell_command(tokens: &[String]) -> Result<Option<String>, String> {
    let Some(first) = tokens.first() else {
        return Ok(None);
    };
    let program = first.rsplit('/').next().unwrap_or(first);
    if !matches!(program, "sh" | "bash" | "zsh" | "dash" | "ksh") {
        return Ok(None);
    }
    let mut index = 1;
    while index < tokens.len() {
        let token = tokens[index].as_str();
        if token == "--" {
            return Ok(None);
        }
        if (!token.starts_with('-') && !token.starts_with('+')) || token.len() == 1 {
            return Ok(None);
        }
        if matches!(
            token,
            "-o" | "+o" | "-O" | "+O" | "--rcfile" | "--init-file"
        ) {
            index += 2;
            continue;
        }
        if token[1..].contains('c') {
            return tokens
                .get(index + 1)
                .map(|inner| Some(inner.clone()))
                .ok_or_else(|| "nested shell -c is missing its command".to_string());
        }
        index += 1;
    }
    Ok(None)
}

fn strip_env_assignments(mut tokens: Vec<String>) -> Vec<String> {
    while tokens
        .first()
        .map(|token| is_env_assignment(token))
        .unwrap_or(false)
    {
        tokens.remove(0);
    }
    tokens
}

fn is_env_assignment(token: &str) -> bool {
    let Some((name, _)) = token.split_once('=') else {
        return false;
    };
    !name.is_empty()
        && name
            .chars()
            .next()
            .map(|character| character.is_ascii_alphabetic() || character == '_')
            .unwrap_or(false)
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '_')
}

fn parse_command(command: &str) -> Result<Vec<String>, String> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut chars = command.chars().peekable();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    while let Some(character) = chars.next() {
        if escaped {
            current.push(character);
            escaped = false;
            continue;
        }
        match quote {
            Some('\'') => {
                current.push(character);
                if character == '\'' {
                    quote = None;
                }
                continue;
            }
            Some('"') => {
                if character == '"' {
                    current.push(character);
                    quote = None;
                    continue;
                }
                if character == '\\' {
                    escaped = true;
                    current.push(character);
                    continue;
                }
                if character == '`' || (character == '$' && chars.peek() == Some(&'(')) {
                    return Err("command substitution requires approval".to_string());
                }
                if character == '$' {
                    return Err("variable expansion requires approval".to_string());
                }
                current.push(character);
                continue;
            }
            _ => {}
        }
        match character {
            '\\' => {
                escaped = true;
                current.push(character);
            }
            '\'' | '"' => {
                quote = Some(character);
                current.push(character);
            }
            '`' => return Err("backtick command substitution requires approval".to_string()),
            '$' => {
                if chars.peek() == Some(&'(') {
                    return Err("command substitution requires approval".to_string());
                }
                return Err("variable expansion requires approval".to_string());
            }
            '(' | ')' => return Err("subshell syntax requires approval".to_string()),
            '>' | '<' => {
                let next = chars.peek().copied();
                if next == Some('&') {
                    let mut duplicate = String::new();
                    duplicate.push('&');
                    chars.next();
                    let mut target = String::new();
                    while let Some(peek) = chars.peek().copied() {
                        if peek.is_ascii_digit() || peek == '-' {
                            target.push(peek);
                            chars.next();
                        } else {
                            break;
                        }
                    }
                    if target.is_empty() {
                        let mut look = chars.clone();
                        while let Some(peek) = look.peek().copied() {
                            if peek.is_whitespace() {
                                look.next();
                            } else {
                                break;
                            }
                        }
                        while let Some(peek) = look.peek().copied() {
                            if peek.is_ascii_digit() || peek == '-' {
                                target.push(peek);
                                look.next();
                            } else {
                                break;
                            }
                        }
                        let boundary = look
                            .peek()
                            .copied()
                            .map(|ch| ch.is_whitespace() || is_shell_boundary(ch))
                            .unwrap_or(true);
                        if target.is_empty() || !boundary {
                            return Err("file redirection requires approval".to_string());
                        }
                        while let Some(peek) = chars.peek().copied() {
                            if peek.is_whitespace() {
                                chars.next();
                            } else {
                                break;
                            }
                        }
                        for _ in 0..target.chars().count() {
                            chars.next();
                        }
                    }
                    let boundary = chars
                        .peek()
                        .copied()
                        .map(|ch| ch.is_whitespace() || is_shell_boundary(ch))
                        .unwrap_or(true);
                    if !boundary {
                        return Err("file redirection requires approval".to_string());
                    }
                    current.push(character);
                    current.push_str(&duplicate);
                    current.push_str(&target);
                    continue;
                }
                return Err("file redirection requires approval".to_string());
            }
            ';' | '\n' => {
                let segment = current.trim().to_string();
                if !segment.is_empty() {
                    segments.push(segment);
                }
                current.clear();
            }
            '|' => {
                if chars.peek() == Some(&'&') {
                    chars.next();
                }
                let segment = current.trim().to_string();
                if !segment.is_empty() {
                    segments.push(segment);
                }
                current.clear();
            }
            '&' => {
                if chars.peek() == Some(&'>') {
                    return Err("file redirection requires approval".to_string());
                }
                if chars.peek() == Some(&'&') {
                    chars.next();
                    let segment = current.trim().to_string();
                    if !segment.is_empty() {
                        segments.push(segment);
                    }
                    current.clear();
                } else {
                    let segment = current.trim().to_string();
                    if !segment.is_empty() {
                        segments.push(segment);
                    }
                    current.clear();
                }
            }
            other => current.push(other),
        }
    }
    if quote.is_some() {
        return Err("unbalanced quote in command".to_string());
    }
    if escaped {
        return Err("trailing escape in command".to_string());
    }
    let segment = current.trim().to_string();
    if !segment.is_empty() {
        segments.push(segment);
    }
    Ok(segments)
}

fn has_parent_component(token: &str) -> bool {
    token
        .split(['/', '\\'])
        .any(|component| component.trim() == "..")
}

fn tokenize(segment: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut has_token = false;
    for character in segment.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            has_token = true;
            continue;
        }
        match quote {
            Some('\'') => {
                if character == '\'' {
                    quote = None;
                } else {
                    current.push(character);
                }
            }
            Some('"') => {
                if character == '"' {
                    quote = None;
                } else if character == '\\' {
                    escaped = true;
                } else {
                    current.push(character);
                }
            }
            _ => match character {
                '\\' => escaped = true,
                '\'' | '"' => {
                    quote = Some(character);
                    has_token = true;
                }
                other if other.is_whitespace() => {
                    if has_token {
                        tokens.push(std::mem::take(&mut current));
                        has_token = false;
                    }
                }
                other => {
                    current.push(other);
                    has_token = true;
                }
            },
        }
    }
    if escaped || quote.is_some() {
        return None;
    }
    if has_token {
        tokens.push(current);
    }
    Some(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowlist(entries: &[&str]) -> ShellAllowlist {
        ShellAllowlist::new(
            true,
            &entries
                .iter()
                .map(|entry| entry.to_string())
                .collect::<Vec<_>>(),
        )
    }

    fn decision(allowlist: &ShellAllowlist, command: &str) -> Option<PolicyDecision> {
        allowlist.evaluate(command).decision
    }

    #[test]
    fn prefix_entries_ask_when_an_argument_traverses_parents() {
        let list = allowlist(&["cat logs", "cargo *"]);
        assert_eq!(
            decision(&list, "cat logs/../../etc/passwd"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "cat logs/../secrets"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(decision(&list, "cat .. "), Some(PolicyDecision::Ask));
        assert_eq!(
            decision(&list, "cargo test ../other"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(decision(&list, "cat logs"), Some(PolicyDecision::Allow));
        assert_eq!(
            decision(&list, "cat logs extra"),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(
            decision(&list, "cargo build a..b"),
            Some(PolicyDecision::Allow)
        );
    }

    #[test]
    fn prefix_entries_match_on_token_boundaries() {
        let list = allowlist(&["cargo test", "git status"]);
        assert_eq!(decision(&list, "cargo test"), Some(PolicyDecision::Allow));
        assert_eq!(
            decision(&list, "cargo test --workspace --all-targets"),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(
            decision(&list, "git status -s"),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(decision(&list, "cargo testify"), Some(PolicyDecision::Ask));
        assert_eq!(
            decision(&list, "cargo testx --all"),
            Some(PolicyDecision::Ask)
        );
        let allowed = list.evaluate("cargo test --all");
        let rule = allowed.rule.unwrap();
        assert_eq!(rule.pattern, "cargo test");
        assert_eq!(rule.label(), "shell allowlist `cargo test`");
        assert!(allowed.explanation.contains("cargo test"));
        let asked = list.evaluate("ls -la");
        assert!(asked.rule.is_none());
        assert!(asked.explanation.contains("did not match any entry"));
    }

    #[test]
    fn glob_entries_match_whole_commands() {
        let list = allowlist(&["cargo *", "git status*"]);
        assert_eq!(decision(&list, "cargo build"), Some(PolicyDecision::Allow));
        assert_eq!(
            decision(&list, "cargo fmt -- --check"),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(
            decision(&list, "git status -sb"),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(decision(&list, "cargo"), Some(PolicyDecision::Ask));
        assert_eq!(decision(&list, "rm -rf x"), Some(PolicyDecision::Ask));
    }

    #[test]
    fn leading_env_assignments_are_stripped_for_matching() {
        let list = allowlist(&["cargo test"]);
        assert_eq!(
            decision(&list, "FOO=1 cargo test --all"),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(
            decision(&list, "RUST_LOG=debug CARGO_TERM_COLOR=never cargo test"),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(decision(&list, "FOO=1 rm -rf x"), Some(PolicyDecision::Ask));
        assert_eq!(
            decision(&list, "FOO=$(whoami) cargo test"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "FOO=`whoami` cargo test"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(decision(&list, "FOO=1"), Some(PolicyDecision::Ask));
    }

    #[test]
    fn pipes_and_operators_require_every_segment_to_match() {
        let list = allowlist(&["cargo test", "tee"]);
        let piped = list.evaluate("cargo test | tee out.log");
        assert_eq!(piped.decision, Some(PolicyDecision::Allow));
        assert_eq!(piped.matching.len(), 2);
        assert!(piped.explanation.contains("cargo test"));
        assert!(piped.explanation.contains("tee"));
        assert_eq!(
            decision(&list, "cargo test && tee out.log"),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(
            decision(&list, "cargo test; tee out.log"),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(
            decision(&list, "cargo test | rm -rf x"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "cargo test && rm -rf x"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "cargo test; rm -rf x"),
            Some(PolicyDecision::Ask)
        );
        let denied_segment = list.evaluate("cargo test | rm -rf x");
        assert!(denied_segment
            .explanation
            .contains("`rm -rf x` did not match"));
    }

    #[test]
    fn subshells_and_command_substitution_always_ask() {
        let list = allowlist(&["cargo test", "echo"]);
        assert_eq!(decision(&list, "(cargo test)"), Some(PolicyDecision::Ask));
        assert_eq!(
            decision(&list, "echo $(cargo test)"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "echo \"$(cargo test)\""),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "echo `cargo test`"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "echo 'literal $(not-a-subshell)'"),
            Some(PolicyDecision::Allow)
        );
        let explanation = list.evaluate("(cargo test)").explanation;
        assert!(explanation.contains("subshell"));
    }

    #[test]
    fn sudo_must_be_part_of_the_allowlisted_entry() {
        let list = allowlist(&["cargo test", "sudo apt-get update"]);
        assert_eq!(
            decision(&list, "sudo cargo test"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "sudo -u root cargo test"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "sudo apt-get update"),
            Some(PolicyDecision::Allow)
        );
        let list_without_sudo = allowlist(&["apt-get update"]);
        assert_eq!(
            decision(&list_without_sudo, "sudo apt-get update"),
            Some(PolicyDecision::Ask)
        );
    }

    #[test]
    fn wrapper_programs_match_the_wrapped_command_not_the_wrapper() {
        let list = allowlist(&["cargo test", "env", "timeout", "nice", "xargs"]);
        for command in [
            "env rm -rf /",
            "env FOO=1 rm -rf /",
            "timeout 5 sh -c 'rm -rf /'",
            "nice -n 10 rm -rf /",
            "xargs rm",
            "env",
            "timeout 30",
            "command rm -rf /",
        ] {
            assert_eq!(
                decision(&list, command),
                Some(PolicyDecision::Ask),
                "{command}"
            );
        }
        assert_eq!(
            decision(&list, "timeout 30 cargo test --all"),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(
            decision(&list, "env cargo test"),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(
            decision(&list, "nice -n 5 cargo test"),
            Some(PolicyDecision::Allow)
        );
        let scoped = allowlist(&["cargo test"]);
        assert_eq!(
            decision(&scoped, "env cargo test"),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(decision(&scoped, "env rm -rf /"), Some(PolicyDecision::Ask));
    }

    #[test]
    fn nested_shell_commands_match_their_inner_commands() {
        let list = allowlist(&["cargo test", "echo"]);
        assert_eq!(
            decision(&list, "bash -c \"cargo test --all\""),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(
            decision(&list, "sh -c 'echo hello'"),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(
            decision(&list, "timeout 5 bash -c 'cargo test'"),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(
            decision(&list, "bash -o pipefail -c 'cargo test'"),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(
            decision(&list, "bash --rcfile ~/.bashrc -c 'echo hello'"),
            Some(PolicyDecision::Allow)
        );
        for command in [
            "bash -c 'rm -rf /'",
            "sh -c 'cargo test && rm -rf /'",
            "bash -c 'cargo test | tee out.log'",
            "bash -c 'echo $(whoami)'",
            "bash -c 'cargo test",
            "bash -c",
            "bash -o pipefail -c 'rm -rf /'",
        ] {
            assert_eq!(
                decision(&list, command),
                Some(PolicyDecision::Ask),
                "{command}"
            );
        }
    }

    #[test]
    fn variable_expansion_and_busybox_ask() {
        let list = allowlist(&["cargo test", "echo", "busybox", "cat logs"]);
        for command in [
            "cargo test $HOME",
            "cargo test ${HOME}",
            "cargo test --target $TARGET",
            "echo $PATH",
            "echo \"$PATH\"",
            "cat logs/$FILE",
            "busybox rm -rf /",
            "busybox sh -c 'rm -rf /'",
        ] {
            assert_eq!(
                decision(&list, command),
                Some(PolicyDecision::Ask),
                "{command}"
            );
        }
        assert_eq!(
            decision(&list, "echo 'literal $PATH'"),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(
            decision(&list, "cargo test --all"),
            Some(PolicyDecision::Allow)
        );
    }

    #[test]
    fn documented_allowlist_guarantees_hold() {
        let list = allowlist(&["cargo test", "cargo build", "cat logs"]);
        let allowed = [
            "cargo test --workspace",
            "cargo build --release",
            "RUST_LOG=debug cargo test",
            "cargo test 2>&1",
            "cat logs extra",
            "env cargo test",
            "env -i cargo test",
            "nohup cargo test",
            "timeout 5 cargo test",
        ];
        for command in allowed {
            assert_eq!(
                decision(&list, command),
                Some(PolicyDecision::Allow),
                "{command}"
            );
        }
        let asked = [
            "cargo testify",
            "cargo test && rm -rf x",
            "cargo test & rm -rf x",
            "cargo test | tee out.log",
            "cargo test > out.txt",
            "cargo test $(whoami)",
            "cargo test $HOME",
            "cargo test \"unbalanced",
            "",
            "cat logs/secrets/key",
            "cat logs/../../etc/passwd",
            "sudo cargo test",
            "xargs cargo test",
            "env rm -rf /",
        ];
        for command in asked {
            assert_eq!(
                decision(&list, command),
                Some(PolicyDecision::Ask),
                "{command}"
            );
        }
        let globbed = allowlist(&["cargo *"]);
        assert_eq!(decision(&globbed, "cargo fmt"), Some(PolicyDecision::Allow));
    }

    #[test]
    fn quoted_arguments_and_redirections_stay_intact() {
        let list = allowlist(&["cargo test", "echo"]);
        assert_eq!(
            decision(&list, "cargo test \"foo bar\""),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(
            decision(&list, "cargo test 2>&1"),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(
            decision(&list, "cargo test > out.txt"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "cargo test >> /etc/cron.d/job"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "cargo test < /etc/shadow"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "cargo test --filter \"a > b\""),
            Some(PolicyDecision::Allow)
        );
        let redirected = list.evaluate("cargo test > ~/.bashrc");
        assert!(
            redirected
                .explanation
                .contains("redirection requires approval"),
            "{}",
            redirected.explanation
        );
        assert_eq!(
            decision(&list, "echo \"a; b | c\""),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(
            decision(&list, "cargo test 'unbalanced"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(decision(&list, "   "), Some(PolicyDecision::Ask));
    }

    #[test]
    fn file_redirection_always_asks() {
        let list = allowlist(&["cargo test", "echo"]);
        assert_eq!(
            decision(&list, "cargo test > out.txt"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "cargo test >> ~/.bashrc"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "cargo test < /etc/shadow"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "cargo test 2>/tmp/err"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "cargo test &> out.txt"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "cargo test <<EOF"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(decision(&list, "echo hi 2>&1"), Some(PolicyDecision::Allow));
        assert_eq!(
            decision(&list, "cargo test >&out.txt"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "cargo test >& out.txt"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "cargo test 2>&1 out.txt"),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(
            decision(&list, "cargo test 2>& 1"),
            Some(PolicyDecision::Allow)
        );
        assert_eq!(
            decision(&list, "cargo test >&1x"),
            Some(PolicyDecision::Ask)
        );
        assert_eq!(
            decision(&list, "echo \"a > b\""),
            Some(PolicyDecision::Allow)
        );
        let explanation = list.evaluate("cargo test > out.txt").explanation;
        assert!(explanation.contains("redirection"));
    }

    #[test]
    fn disabled_allowlist_and_empty_entries_do_not_decide() {
        let disabled = ShellAllowlist::new(false, &["cargo test".to_string()]);
        assert!(!disabled.is_enabled());
        let evaluation = disabled.evaluate("cargo test");
        assert_eq!(evaluation.decision, None);
        let empty = ShellAllowlist::new(true, &["   ".to_string(), String::new()]);
        assert!(empty.entries().is_empty());
        assert_eq!(
            empty.evaluate("cargo test").decision,
            Some(PolicyDecision::Ask)
        );
    }
}
