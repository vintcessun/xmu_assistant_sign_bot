#!/usr/bin/env python3
"""External, bounded NapCat health checks. Default is read-only (--recover opts in)."""
import argparse
import fcntl
import json
import os
from pathlib import Path
import re
import subprocess
import time
import urllib.error
import urllib.request

SERVICE = "napcat-qq.service"
CONFIG = Path("/root/Napcat/opt/QQ/resources/app/app_launcher/napcat/config/onebot11_3451169043.json")
STATE_DIR = Path("/var/lib/napcat-watchdog")
FAILURES = 3
GRACE = 120
COOLDOWN = 900
MAX_RESTARTS = 2
X_LIMIT = 220  # Xvfb default maximum is 256; leave headroom.


def run(args):
    return subprocess.run(args, check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          universal_newlines=True, timeout=12).stdout


def save(path, data):
    tmp = path.with_suffix(".tmp")
    tmp.write_text(json.dumps(data, ensure_ascii=False), encoding="utf-8")
    os.chmod(tmp, 0o600)
    os.replace(tmp, path)


def status_problem(reply):
    if not isinstance(reply, dict) or reply.get("status") != "ok" or reply.get("retcode") != 0:
        return "probe-invalid-response"
    data = reply.get("data")
    if not isinstance(data, dict) or not isinstance(data.get("online"), bool) or not isinstance(data.get("good"), bool):
        return "probe-invalid-response"
    if not data["online"]:
        return "qq-offline"
    if not data["good"]:
        return "qq-unhealthy"
    return None


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def probe(config, native=False):
    servers = config["network"]["httpServers"]
    server = next(s for s in servers if s.get("enable") and s.get("host") in ("127.0.0.1", "localhost"))
    headers = {"Content-Type": "application/json"}
    if server.get("token"):
        headers["Authorization"] = "Bearer " + server["token"]
    action = "get_robot_uin_range" if native else "get_status"
    req = urllib.request.Request("http://127.0.0.1:{}/{}".format(int(server["port"]), action), data=b"{}", headers=headers)
    # Ignore inherited proxy variables for the loopback health check.
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
    try:
        with opener.open(req, timeout=8) as response:
            reply = json.load(response)
            if native:
                # Unlike get_status, this action awaits QQ's native RobotService.
                # No user profile, message send or login credentials are requested.
                if not isinstance(reply, dict) or reply.get("status") != "ok" or reply.get("retcode") != 0 or not isinstance(reply.get("data"), list):
                    return "native-probe-invalid-response"
                return None
            return status_problem(reply)
    except urllib.error.HTTPError as exc:
        if exc.code in (301, 302, 303, 307, 308, 401, 403, 404):
            # Bad credentials/endpoint are not fixed by restarting QQ.
            raise RuntimeError("probe-configuration-error") from None
        return "native-probe-http-error" if native else "probe-http-error"
    except (urllib.error.URLError, TimeoutError, OSError, ValueError):
        return "native-probe-unreachable-or-invalid" if native else "probe-unreachable-or-invalid"


def xvfb_pids(control_group):
    for base in (Path("/sys/fs/cgroup"), Path("/sys/fs/cgroup/pids")):
        path = base / control_group.lstrip("/") / "cgroup.procs"
        if path.exists():
            result = []
            for pid in path.read_text().split():
                try:
                    if Path("/proc", pid, "comm").read_text().strip() == "Xvfb":
                        result.append(int(pid))
                except FileNotFoundError:
                    pass
            return result
    raise RuntimeError("service-cgroup-unavailable")


def count_x_clients(text, pids):
    # Count only established endpoints owned by THIS service's Xvfb, not listeners,
    # unrelated displays, QQ client-side sockets, or TCP/WebSocket users.
    patterns = [re.compile(r'"Xvfb",pid=' + str(pid) + r',') for pid in pids]
    return sum(1 for line in text.splitlines() if "ESTAB" in line and any(p.search(line) for p in patterns))


def x_client_owners(text, pids):
    """Map Xvfb server peers to owning processes, without logging argv/secrets."""
    rows = []
    for line in text.splitlines():
        fields = line.split()
        if "ESTAB" not in fields:
            continue
        index = fields.index("ESTAB")
        if len(fields) <= index + 6:
            continue
        rows.append((fields[index + 4], fields[index + 6], line))
    patterns = [re.compile(r'"Xvfb",pid=' + str(pid) + r',') for pid in pids]
    peers = {peer for _, peer, line in rows if any(p.search(line) for p in patterns)}
    counts = {}
    for inode, _, line in rows:
        if inode not in peers:
            continue
        # A socket can be inherited by several processes. Keep the owner list
        # as one label rather than double-counting that client connection.
        owners = sorted(set(re.findall(r'"([^"\\n]+)",pid=(\d+),', line)))
        label = ",".join(name + ":" + pid for name, pid in owners) or "unknown"
        counts[label] = counts.get(label, 0) + 1
    missing = len(peers) - sum(counts.values())
    if missing > 0:
        counts["unresolved"] = missing
    return counts


def observe():
    raw = run(["systemctl", "show", SERVICE, "-p", "ActiveState", "-p", "SubState", "-p", "MainPID", "-p", "ControlGroup", "-p", "ActiveEnterTimestampMonotonic", "-p", "InvocationID"])
    fields = dict(line.split("=", 1) for line in raw.splitlines() if "=" in line)
    obs = {"active": fields.get("ActiveState") == "active" and fields.get("SubState") == "running", "pid": fields.get("MainPID"), "invocation": fields.get("InvocationID")}
    if not obs["active"]:
        return obs  # Never undo an operator's stop or interfere with systemd recovery.
    obs["age"] = time.monotonic() - int(fields["ActiveEnterTimestampMonotonic"]) / 1_000_000
    config = json.loads(CONFIG.read_text())
    obs["problem"] = probe(config)
    if not obs["problem"]:
        obs["problem"] = probe(config, native=True)
    pids = xvfb_pids(fields["ControlGroup"])
    if not pids:
        obs["problem"] = obs["problem"] or "xvfb-missing"
        obs["x_clients"] = 0
    else:
        sockets = run(["ss", "-xnp"])
        obs["x_clients"] = count_x_clients(sockets, pids)
        obs["x_client_owners"] = x_client_owners(sockets, pids)
    if not obs["invocation"]:
        raise RuntimeError("service-invocation-unavailable")
    recent = run(["journalctl", "-u", SERVICE, "_SYSTEMD_INVOCATION_ID=" + obs["invocation"], "--since", "120 seconds ago", "-n", "2000", "--no-pager", "-o", "cat"])
    obs["x_limit_errors"] = recent.count("Maximum number of clients reached")
    if obs["x_clients"] >= X_LIMIT and obs["x_limit_errors"]:
        obs["problem"] = "x-display-exhaustion"
    return obs


def decide(old, obs, now):
    state = dict(old)
    state["restarts"] = [t for t in old.get("restarts", []) if t > now - 3600]
    same_instance = old.get("pid") == obs.get("pid") and old.get("invocation") == obs.get("invocation")
    same_problem = old.get("problem") == obs.get("problem")
    count = old.get("failures", 0) if same_instance and same_problem else 0
    state.update(pid=obs.get("pid"), invocation=obs.get("invocation"), problem=obs.get("problem"), observation=obs, checked_at=now)
    if not obs.get("active") or obs.get("age", 0) < GRACE:
        state["failures"] = 0
        return state, "skip"
    if not obs.get("problem"):
        state["failures"] = 0
        return state, "healthy"
    state["failures"] = count + 1
    if state["failures"] < FAILURES:
        return state, "confirming"
    history = state["restarts"]
    if history and now - max(history) < COOLDOWN:
        return state, "cooldown"
    if len(history) >= MAX_RESTARTS:
        return state, "rate-limited"
    return state, "restart"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--recover", action="store_true")
    args = parser.parse_args()
    STATE_DIR.mkdir(parents=True, exist_ok=True, mode=0o700)
    with (STATE_DIR / "lock").open("w") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            print("watchdog already running")
            return
        path = STATE_DIR / "state.json"
        try:
            old = json.loads(path.read_text()) if path.exists() else {}
            if Path("/run/napcat-watchdog.inhibit").exists():
                if args.recover:
                    old["failures"] = 0
                    save(path, old)
                print("watchdog inhibited by operator", flush=True)
                return
            obs = observe()
            state, action = decide(old, obs, time.time())
        except Exception as exc:
            # Tool/configuration errors must not turn into repeated QQ restarts.
            print("watchdog inspection failed: " + type(exc).__name__, flush=True)
            if args.recover and path.exists():
                try:
                    previous = json.loads(path.read_text())
                    previous["failures"] = 0
                    save(path, previous)
                except Exception:
                    pass
            raise SystemExit(1)
        print(json.dumps({"action": action, "recover": args.recover, **state}, ensure_ascii=False), flush=True)
        if not args.recover:
            return
        if action == "restart":
            # Persist budget and diagnostic observation BEFORE attempting any restart.
            state["restarts"].append(time.time())
            state["failures"] = 0
            save(STATE_DIR / "last-incident.json", state)
            save(path, state)
            # Recheck service identity: avoid restarting a replacement/new process.
            current = run(["systemctl", "show", SERVICE, "-p", "MainPID", "--value"]).strip()
            active = run(["systemctl", "show", SERVICE, "-p", "ActiveState", "--value"]).strip()
            invocation = run(["systemctl", "show", SERVICE, "-p", "InvocationID", "--value"]).strip()
            if current != obs["pid"] or invocation != obs["invocation"] or active != "active" or Path("/run/napcat-watchdog.inhibit").exists():
                print("service changed during inspection; restart cancelled", flush=True)
                return
            subprocess.run(["systemctl", "try-restart", SERVICE], check=True, timeout=45)
            print("NapCat restart requested; next timer tick verifies health", flush=True)
        else:
            save(path, state)


if __name__ == "__main__":
    main()
