#!/usr/bin/env python3
"""Soak and resource audit for the tipple CLI against a stub Anthropic provider.

Drives `tipple run` through a long scripted session (large tool results and
repeated compactions) and fails when the process leaks memory, file handles,
threads, or temp files.

Usage:
  scripts/soak.py --binary target/debug/tipple
  scripts/soak.py --binary target/debug/tipple --turns 300 --json report.json
"""
import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

DEFAULTS = {
    "turns": 300,
    "max_rss_mb": 128.0,
    "max_fds": 64,
    "max_threads": 32,
    "max_seconds": 120.0,
    "max_exit_timeout": 15.0,
}


class Stub:
    def __init__(self, turns):
        self.turns = turns
        self.requests = 0
        self.tool_turns = 0
        self.summary_turns = 0
        self.lock = threading.Lock()


def sse(events):
    return "".join(f"data: {json.dumps(event)}\n\n" for event in events).encode()


def text_reply(text):
    return sse([
        {"type": "message_start", "message": {"usage": {"input_tokens": 20, "output_tokens": 0}}},
        {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}},
        {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": text}},
        {"type": "content_block_stop", "index": 0},
        {"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 5}},
        {"type": "message_stop"},
    ])


def tool_reply(turn):
    args = json.dumps({"path": "big.txt"})
    return sse([
        {"type": "message_start", "message": {"usage": {"input_tokens": 100, "output_tokens": 0}}},
        {
            "type": "content_block_start",
            "index": 0,
            "content_block": {"type": "tool_use", "id": f"toolu_{turn}", "name": "read", "input": {}},
        },
        {"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": args}},
        {"type": "content_block_stop", "index": 0},
        {"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 10}},
        {"type": "message_stop"},
    ])


def make_handler(stub):
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *args):
            pass

        def do_POST(self):
            length = int(self.headers.get("content-length") or 0)
            body = self.rfile.read(length) if length else b""
            try:
                payload = json.loads(body)
            except Exception:
                payload = {}
            is_summary = "Summarize the conversation so far" in json.dumps(payload)[:2_000_000]
            with stub.lock:
                stub.requests += 1
                if is_summary:
                    stub.summary_turns += 1
                    reply = text_reply("summary of earlier work")
                else:
                    stub.tool_turns += 1
                    reply = text_reply("soak finished") if stub.tool_turns >= stub.turns else tool_reply(stub.tool_turns)
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Content-Length", str(len(reply)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(reply)
            self.wfile.flush()

    return Handler


def read_proc(pid):
    info = {}
    try:
        with open(f"/proc/{pid}/status") as handle:
            for line in handle:
                if line.startswith(("VmRSS:", "Threads:")):
                    key, _, rest = line.partition(":")
                    info[key] = int(rest.strip().split()[0])
    except OSError:
        return None
    if "VmRSS" not in info:
        return None
    try:
        info["fds"] = len(os.listdir(f"/proc/{pid}/fd"))
    except OSError:
        info["fds"] = -1
    return info


def write_config(root, config_dir, port):
    os.makedirs(os.path.join(config_dir, "tippletree"), exist_ok=True)
    config = f"""
[general]
default_provider = "anthropic"
default_model = "claude-3-5-haiku-20241022"

[providers.anthropic]
api_key = "test-key"
base_url = "http://127.0.0.1:{port}"

[tools]
default = "allow"

[compaction]
threshold = 0.15
keep_recent_turns = 2
"""
    with open(os.path.join(config_dir, "tippletree", "config.toml"), "w") as handle:
        handle.write(config)


def run(args):
    if not os.path.isfile(args.binary):
        print(f"soak: binary not found: {args.binary}", file=sys.stderr)
        return 2
    root = tempfile.mkdtemp(prefix="tipple-soak-")
    config_dir = os.path.join(root, "config")
    state_dir = os.path.join(root, "state")
    work_dir = os.path.join(root, "work")
    tmp_dir = os.path.join(root, "tmp")
    for path in (state_dir, work_dir, tmp_dir):
        os.makedirs(path, exist_ok=True)
    with open(os.path.join(work_dir, "big.txt"), "w") as handle:
        for index in range(2200):
            handle.write(f"line {index:05d} " + ("x" * 40) + "\n")
    stub = Stub(args.turns)
    server = ThreadingHTTPServer(("127.0.0.1", 0), make_handler(stub))
    port = server.server_address[1]
    threading.Thread(target=server.serve_forever, daemon=True).start()
    write_config(root, config_dir, port)
    env = dict(os.environ)
    env.update({
        "XDG_CONFIG_HOME": config_dir,
        "XDG_STATE_HOME": state_dir,
        "HOME": root,
        "TMPDIR": tmp_dir,
        "TERM": "dumb",
        "NO_COLOR": "1",
    })
    for key in ("ANTHROPIC_API_KEY", "OPENAI_API_KEY", "TIPPLETREE_DEMO"):
        env.pop(key, None)
    stdout_path = os.path.join(root, "stdout.log")
    stderr_path = os.path.join(root, "stderr.log")
    started = time.time()
    process = subprocess.Popen(
        [
            args.binary, "run",
            "--provider", "anthropic",
            "--model", "claude-3-5-haiku-20241022",
            "--cwd", work_dir,
            "--max-turns", str(args.turns + 5),
            "--json",
            "run the soak loop",
        ],
        env=env,
        cwd=work_dir,
        stdout=open(stdout_path, "w"),
        stderr=open(stderr_path, "w"),
    )
    peak = {"rss_kb": 0, "fds": 0, "threads": 0}
    session_dir = os.path.join(state_dir, "tippletree", "sessions")
    last_size = -1
    last_change = time.time()
    timed_out = False
    while process.poll() is None:
        info = read_proc(process.pid)
        if info:
            peak["rss_kb"] = max(peak["rss_kb"], info["VmRSS"])
            peak["fds"] = max(peak["fds"], info["fds"])
            peak["threads"] = max(peak["threads"], info["Threads"])
        size = 0
        try:
            for name in os.listdir(session_dir):
                size += os.path.getsize(os.path.join(session_dir, name))
        except OSError:
            pass
        if size != last_size:
            last_size = size
            last_change = time.time()
        if time.time() - last_change > args.max_exit_timeout:
            timed_out = True
            process.kill()
            break
        time.sleep(0.05)
    process.wait()
    elapsed = time.time() - started
    server.shutdown()
    leftovers = []
    for dirpath, _, files in os.walk(tmp_dir):
        for name in files:
            leftovers.append(os.path.relpath(os.path.join(dirpath, name), tmp_dir))
    report = {
        "turns": args.turns,
        "exit_code": process.returncode,
        "elapsed_s": round(elapsed, 2),
        "requests": stub.requests,
        "tool_turns": stub.tool_turns,
        "summary_turns": stub.summary_turns,
        "rss_peak_mb": round(peak["rss_kb"] / 1024.0, 1),
        "fds_peak": peak["fds"],
        "threads_peak": peak["threads"],
        "tmp_leftovers": sorted(leftovers),
        "stalled_after_last_event": timed_out,
    }
    failures = []
    if process.returncode != 0:
        failures.append(f"exit code {process.returncode}")
    if timed_out:
        failures.append("process stalled after the last event")
    if stub.tool_turns < args.turns:
        failures.append(f"only {stub.tool_turns} of {args.turns} turns ran")
    if args.turns >= 100 and stub.summary_turns < 1:
        failures.append("no compaction occurred (threshold or context window regression)")
    if report["rss_peak_mb"] > args.max_rss_mb:
        failures.append(f"rss peak {report['rss_peak_mb']} MB > {args.max_rss_mb} MB")
    if report["fds_peak"] > args.max_fds:
        failures.append(f"fd peak {report['fds_peak']} > {args.max_fds}")
    if report["threads_peak"] > args.max_threads:
        failures.append(f"thread peak {report['threads_peak']} > {args.max_threads}")
    if leftovers:
        failures.append(f"temp files left behind: {leftovers[:5]}")
    if elapsed > args.max_seconds:
        failures.append(f"elapsed {report['elapsed_s']} s > {args.max_seconds} s")
    report["failures"] = failures
    if args.json:
        with open(args.json, "w") as handle:
            json.dump(report, handle, indent=2)
    print(
        "soak: "
        f"{report['turns']} turns, {report['elapsed_s']} s, "
        f"peak rss {report['rss_peak_mb']} MB, fds {report['fds_peak']}, "
        f"threads {report['threads_peak']}, compactions {report['summary_turns']}, "
        f"tmp leftovers {len(leftovers)}"
    )
    if failures:
        for failure in failures:
            print(f"soak: FAIL: {failure}", file=sys.stderr)
        shutil.rmtree(root, ignore_errors=True)
        return 1
    shutil.rmtree(root, ignore_errors=True)
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", default="target/debug/tipple", help="path to the tipple binary")
    parser.add_argument("--turns", type=int, default=DEFAULTS["turns"])
    parser.add_argument("--max-rss-mb", type=float, default=DEFAULTS["max_rss_mb"])
    parser.add_argument("--max-fds", type=int, default=DEFAULTS["max_fds"])
    parser.add_argument("--max-threads", type=int, default=DEFAULTS["max_threads"])
    parser.add_argument("--max-seconds", type=float, default=DEFAULTS["max_seconds"])
    parser.add_argument("--max-exit-timeout", type=float, default=DEFAULTS["max_exit_timeout"])
    parser.add_argument("--json", help="write the full report to this path")
    sys.exit(run(parser.parse_args()))


if __name__ == "__main__":
    main()
