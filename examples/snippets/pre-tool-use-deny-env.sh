#!/usr/bin/env bash
# Example pre_tool_use hook: block writes that touch .env files.
# Register it in config.toml:
#
# [[hooks.entries]]
# event = "pre_tool_use"
# matcher = "write*"
# command = "/home/me/.config/tippletree/hooks/pre-tool-use-deny-env.sh"
# timeout = 2000

payload=$(cat)
case "$payload" in
  *.env*)
    echo "refusing to write .env files; edit secrets by hand" >&2
    exit 2
    ;;
esac
exit 0
