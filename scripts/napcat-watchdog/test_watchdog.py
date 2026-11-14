import importlib.util
from pathlib import Path
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("watchdog", Path(__file__).with_name("watchdog.py"))
w = importlib.util.module_from_spec(spec)
spec.loader.exec_module(w)


class WatchdogTests(unittest.TestCase):
    def obs(self, **changes):
        return {**dict(active=True, pid="123", age=500, problem=None), **changes}

    def test_bot_unit_does_not_propagate_qq_shutdown(self):
        unit = Path(__file__).with_name("xmu-assistant-bot.service").read_text()
        directives = [line.strip() for line in unit.splitlines() if not line.lstrip().startswith("#")]
        self.assertIn("Wants=napcat-qq.service", directives)
        self.assertIn("After=napcat-qq.service", directives)
        for line in directives:
            if line.startswith(("Requires=", "BindsTo=", "PartOf=")):
                self.assertNotIn("napcat-qq.service", line)

    def test_x_owners_follow_only_target_server_peer_inodes(self):
        text = '\n'.join([
            'u_str ESTAB 0 0 @/tmp/.X11-unix/X99 100 * 200 users:(("Xvfb",pid=10,fd=3))',
            'u_str ESTAB 0 0 * 200 * 100 users:(("qq",pid=20,fd=4))',
            'u_str ESTAB 0 0 @/tmp/.X11-unix/X99 101 * 201 users:(("Xvfb",pid=10,fd=5))',
            'u_str ESTAB 0 0 @/tmp/.X11-unix/X88 102 * 202 users:(("Xvfb",pid=99,fd=6))',
            'u_str ESTAB 0 0 * 202 * 102 users:(("other",pid=88,fd=7))',
        ])
        self.assertEqual(w.x_client_owners(text, [10]), {"qq:20": 1, "unresolved": 1})
        self.assertEqual(w.x_client_owners(text, []), {})

    def test_x_owners_count_inherited_socket_once(self):
        text = '\n'.join([
            'u_str ESTAB 0 0 @/tmp/.X11-unix/X99 100 * 200 users:(("Xvfb",pid=10,fd=3))',
            'u_str ESTAB 0 0 * 200 * 100 users:(("qq",pid=21,fd=4),("qq",pid=20,fd=4))',
        ])
        self.assertEqual(w.x_client_owners(text, [10]), {"qq:20,qq:21": 1})

    def test_no_messages_is_not_a_failure(self):
        state, action = w.decide({}, self.obs(), 5000)
        self.assertEqual(action, "healthy")
        self.assertEqual(state["failures"], 0)

    def test_three_consecutive_failures_required(self):
        state = {}
        for t in range(3):
            state, action = w.decide(state, self.obs(problem="qq-offline"), 5000 + t * 30)
            self.assertEqual(action, "restart" if t == 2 else "confirming")

    def test_success_resets_confirmation(self):
        state = {"pid": "123", "failures": 2}
        state, _ = w.decide(state, self.obs(), 5000)
        self.assertEqual(w.decide(state, self.obs(problem="timeout"), 5030)[1], "confirming")

    def test_stopped_service_is_never_started(self):
        state, action = w.decide({"pid": "123", "failures": 100}, self.obs(active=False), 5000)
        self.assertEqual((action, state["failures"]), ("skip", 0))

    def test_startup_grace(self):
        self.assertEqual(w.decide({}, self.obs(age=119, problem="qq-offline"), 5000)[1], "skip")

    def test_new_pid_resets_failures(self):
        self.assertEqual(w.decide({"pid": "99", "failures": 2}, self.obs(problem="timeout"), 5000)[1], "confirming")

    def test_restart_cooldown(self):
        self.assertEqual(w.decide({"pid": "123", "problem": "timeout", "failures": 2, "restarts": [4500]}, self.obs(problem="timeout"), 5000)[1], "cooldown")

    def test_hourly_budget(self):
        old = {"pid": "123", "problem": "timeout", "failures": 2, "restarts": [3000, 4000]}
        self.assertEqual(w.decide(old, self.obs(problem="timeout"), 5000)[1], "rate-limited")

    def test_old_budget_expires(self):
        old = {"pid": "123", "problem": "timeout", "failures": 2, "restarts": [1000, 1100]}
        self.assertEqual(w.decide(old, self.obs(problem="timeout"), 5000)[1], "restart")

    def test_changed_invocation_resets_failures(self):
        old = {"pid": "123", "invocation": "old", "problem": "timeout", "failures": 2}
        self.assertEqual(w.decide(old, self.obs(invocation="new", problem="timeout"), 5000)[1], "confirming")

    def test_different_errors_do_not_combine_into_three_failures(self):
        old = {"pid": "123", "problem": "qq-offline", "failures": 2}
        self.assertEqual(w.decide(old, self.obs(problem="timeout"), 5000)[1], "confirming")

    def test_probe_disables_proxy_and_does_not_follow_redirects(self):
        config = {"network": {"httpServers": [{"enable": True, "host": "127.0.0.1", "port": 3000, "token": "test-token"}]}}
        response = unittest.mock.MagicMock()
        response.__enter__.return_value.read.return_value = b'{"status":"ok","retcode":0,"data":{"online":true,"good":true}}'
        opener = unittest.mock.Mock()
        opener.open.return_value = response
        with patch.object(w.urllib.request, "build_opener", return_value=opener) as build:
            self.assertIsNone(w.probe(config))
            args = build.call_args[0]
            self.assertIsInstance(args[0], w.urllib.request.ProxyHandler)
            self.assertEqual(args[0].proxies, {})
            self.assertIsInstance(args[1], w.NoRedirect)
        self.assertIsNone(w.NoRedirect().redirect_request(None, None, 302, "redirect", {}, "https://example.org"))

    def test_bad_token_is_configuration_error_not_restart_signal(self):
        config = {"network": {"httpServers": [{"enable": True, "host": "127.0.0.1", "port": 3000}]}}
        opener = unittest.mock.Mock()
        opener.open.side_effect = w.urllib.error.HTTPError("local", 401, "unauthorized", {}, None)
        with patch.object(w.urllib.request, "build_opener", return_value=opener):
            with self.assertRaises(RuntimeError):
                w.probe(config)

    def test_native_probe_requires_a_native_action_reply(self):
        config = {"network": {"httpServers": [{"enable": True, "host": "127.0.0.1", "port": 3000}]}}
        opener = unittest.mock.Mock()
        for raw, expected in [(b'{"status":"ok","retcode":0,"data":[]}', None), (b'{"status":"ok","retcode":0,"data":{"online":true,"good":true}}', "native-probe-invalid-response")]:
            response = unittest.mock.MagicMock()
            response.__enter__.return_value.read.return_value = raw
            opener.open.return_value = response
            with patch.object(w.urllib.request, "build_opener", return_value=opener):
                self.assertEqual(w.probe(config, native=True), expected)
                self.assertTrue(opener.open.call_args[0][0].full_url.endswith('/get_robot_uin_range'))

    def test_native_probe_timeout_is_distinct(self):
        config = {"network": {"httpServers": [{"enable": True, "host": "127.0.0.1", "port": 3000}]}}
        opener = unittest.mock.Mock()
        opener.open.side_effect = TimeoutError()
        with patch.object(w.urllib.request, "build_opener", return_value=opener):
            self.assertEqual(w.probe(config, native=True), "native-probe-unreachable-or-invalid")

    def test_probe_timeout_is_a_failure(self):
        config = {"network": {"httpServers": [{"enable": True, "host": "127.0.0.1", "port": 3000}]}}
        opener = unittest.mock.Mock()
        opener.open.side_effect = TimeoutError()
        with patch.object(w.urllib.request, "build_opener", return_value=opener):
            self.assertEqual(w.probe(config), "probe-unreachable-or-invalid")

    def test_status_must_be_valid_and_online(self):
        self.assertIsNone(w.status_problem({"status": "ok", "retcode": 0, "data": {"online": True, "good": True}}))
        self.assertEqual(w.status_problem({"status": "ok", "retcode": 0, "data": {"online": False, "good": True}}), "qq-offline")
        for value in (None, [], {}, {"status": "ok", "retcode": 0, "data": {"online": "true", "good": True}}):
            self.assertEqual(w.status_problem(value), "probe-invalid-response")

    def test_x_clients_are_scoped_to_service_and_established(self):
        text = '\n'.join([
            'u_str ESTAB 0 0 @/tmp/.X11-unix/X99 1 * 2 users:(("Xvfb",pid=42,fd=8))',
            'u_str ESTAB 0 0 @/tmp/.X11-unix/X99 3 * 4 users:(("Xvfb",pid=42,fd=9))',
            'u_str LISTEN 0 0 @/tmp/.X11-unix/X99 5 * 0 users:(("Xvfb",pid=42,fd=6))',
            'u_str ESTAB 0 0 @/tmp/.X11-unix/X100 6 * 7 users:(("Xvfb",pid=420,fd=8))',
            'u_str ESTAB 0 0 * 2 * 1 users:(("qq",pid=50,fd=20))'])
        self.assertEqual(w.count_x_clients(text, [42]), 2)
        self.assertEqual(w.count_x_clients(text, []), 0)

    def test_x_failure_requires_both_pressure_and_recent_errors(self):
        for clients, errors, expected in [(8, 0, None), (8, 1, None), (230, 0, None), (230, 1, "x-display-exhaustion")]:
            fields = 'ActiveState=active\nSubState=running\nMainPID=123\nControlGroup=/unit\nActiveEnterTimestampMonotonic=0\nInvocationID=abc'
            with patch.object(w, "run", side_effect=[fields, 'ss', 'Maximum number of clients reached' if errors else '']), patch.object(w, "probe", return_value=None), patch.object(w, "xvfb_pids", return_value=[42]), patch.object(w, "count_x_clients", return_value=clients), patch.object(w.Path, "read_text", return_value='{}'):
                self.assertEqual(w.observe()["problem"], expected)


if __name__ == "__main__":
    unittest.main()
