#!/usr/bin/env bash
# Example permission_decision hook: auto-allow read-only shell commands and
# block destructive ones before the permission gate.
#
# Register it in config.toml:
#
# [[hooks.entries]]
# event = "permission_decision"
# matcher = "shell"
# command = "/home/me/.config/tippletree/hooks/permission-decision-guard.sh"
# timeout = 2000

payload=$(cat)
command=$(printf '%s' "$payload" | sed -n 's/.*"command"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p')

case "$command" in
  "git status"*|"git diff"*|"ls"*|"cat "*)
    printf '{"decision":"allow","reason":"read-only shell command"}'
    exit 0
    ;;
  *"rm -rf"*|*"git reset --hard"*|*"git push --force"*)
    printf '{"decision":"deny","reason":"destructive shell command blocked by permission_decision hook"}'
    exit 0
    ;;
esac
exit 0
