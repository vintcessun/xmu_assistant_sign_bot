#!/usr/bin/env python3
"""推送加速 / JPush 对照 / 性能 的日报。在服务器上跑（Python 3.6 兼容）。

    python3 jpush_report.py                 # 今天（服务器本地时区）
    python3 jpush_report.py --since "2026-10-12 07:00" --until "2026-10-12 12:00"

数据来源：
- `journalctl -u xmu-assistant-bot` 里以「JPush」「推送加速」开头的日志和签到相关告警；
- perf_sampler.sh 写的 CSV（默认 /root/bot/data/stats/perf-YYYYMMDD.csv）。

末尾「疑点」一节列出需要人看的情况：疑似漏推、加速超时（签到结束后可能仍留在列表里）、
单人进度查询过多、连接频繁断开、签到失败等。
"""

import argparse
import csv
import datetime as dt
import os
import re
import statistics
import subprocess
import sys

SERVICE = "xmu-assistant-bot"
STATS_DIR = "/root/bot/data/stats"
# 单人在一场加速里被借会话查进度超过这么多次就标出来（5 分钟 × 3–5 秒 ≈ 75 是全场上限）。
PROBE_ALERT = 30

ANSI = re.compile(r"\x1b\[[0-9;]*m")
# 值可能带空格（`error=%e` 这类 Display 字段不加引号），一直取到下一个 ` key=` 为止。
FIELD = re.compile(r'(\w+)=("(?:[^"\\]|\\.)*"|.*?)(?=\s+\w+=|$)')
HEAD = re.compile(r"^(\S+)\s+(\w+)\s+ThreadId\(\d+\)\s+(\S+):\s+(.*)$")


def parse_line(line):
    m = HEAD.match(ANSI.sub("", line))
    if not m:
        return None
    ts, level, target, rest = m.groups()
    # 消息在前、字段在后；消息里本身不含 `key=`。
    first = FIELD.search(rest)
    msg = rest[: first.start()].strip() if first else rest.strip()
    fields = {}
    for k, v in FIELD.findall(rest):
        if v.startswith('"'):
            v = v[1:-1]
        fields.setdefault(k, v)
    return {"ts": ts, "level": level, "target": target, "msg": msg, "f": fields}


def num(v):
    try:
        return float(v)
    except (TypeError, ValueError):
        return None


def describe(values):
    values = [v for v in values if v is not None]
    if not values:
        return "无数据"
    values.sort()
    p90 = values[min(len(values) - 1, int(len(values) * 0.9))]
    return "n={} 最小={:.1f} 中位={:.1f} 平均={:.1f} P90={:.1f} 最大={:.1f}".format(
        len(values), values[0], statistics.median(values), statistics.mean(values), p90, values[-1]
    )


def read_journal(since, until):
    cmd = ["journalctl", "-u", SERVICE, "--no-pager", "-o", "cat", "--since", since]
    if until:
        cmd += ["--until", until]
    out = subprocess.run(cmd, stdout=subprocess.PIPE, universal_newlines=True).stdout
    return [e for e in (parse_line(l) for l in out.splitlines()) if e]


def section(title):
    print("\n== {} ==".format(title))


def report_jpush(events, issues):
    section("JPush 连接")
    connects = [e for e in events if e["msg"] == "JPush 已连上并订阅课程"]
    drops = [e for e in events if e["msg"] == "JPush 连接断开"]
    print("连上并订阅 {} 次（新注册设备 {}），断开 {} 次".format(
        len(connects), sum(e["f"].get("registered") == "true" for e in connects), len(drops)))
    reasons = {}
    for e in drops:
        r = re.sub(r"\d+", "N", e["f"].get("error", "?"))[:80]
        reasons[r] = reasons.get(r, 0) + 1
    for r, c in sorted(reasons.items(), key=lambda x: -x[1]):
        print("  断开原因 {:>3} × {}".format(c, r))
    per_course = {}
    for e in drops:
        c = e["f"].get("course_id")
        per_course[c] = per_course.get(c, 0) + 1
    for c, n in per_course.items():
        if n >= 3:
            issues.append("课程 {} 的连接断开了 {} 次".format(c, n))

    section("推送")
    pushes = [e for e in events if e["msg"] == "JPush 收到推送"]
    by_event = {}
    for e in pushes:
        k = e["f"].get("event", "?")
        by_event[k] = by_event.get(k, 0) + 1
    print("共 {} 条：{}".format(len(pushes), "，".join(
        "{} {}".format(k, v) for k, v in sorted(by_event.items(), key=lambda x: -x[1]))))
    late = [e for e in pushes if num(e["f"].get("poll_lead_secs")) is not None]
    if late:
        print("比轮询还晚到的推送 {} 条（这些在对照里的 push_missing 是误报）".format(len(late)))
    return {e["f"].get("rollcall_id") for e in late}


def report_compare(events, late_push_ids, issues):
    section("轮询对照（每场签到第一次被轮询发现）")
    polls = [e for e in events if e["msg"] == "JPush 对照：轮询发现签到"]
    subscribed = [e for e in polls if e["f"].get("subscribed_secs") != "未订阅"]
    with_push = [e for e in polls if e["f"].get("push_lead_secs") != "推送未到"]
    print("共 {} 场；轮询发现时这门课已订阅 {} 场；推送先到 {} 场".format(
        len(polls), len(subscribed), len(with_push)))
    print("推送领先轮询(秒)  " + describe([num(e["f"].get("push_lead_secs")) for e in with_push]))
    print("签到发起→轮询发现(秒)  " + describe([num(e["f"].get("poll_delay_secs")) for e in polls]))
    kinds = {}
    for e in polls:
        k = e["f"].get("kind", "?")
        kinds[k] = kinds.get(k, 0) + 1
    print("类型分布：" + "，".join("{} {}".format(k, v) for k, v in kinds.items()))
    missing = [e for e in polls if e["f"].get("push_missing") == "true"
               and e["f"].get("rollcall_id") not in late_push_ids]
    eligible = [e for e in polls if e["f"].get("subscribed_secs") != "未订阅"
                and e["f"].get("poll_delay_secs") not in (None, "?")
                and num(e["f"].get("subscribed_secs")) is not None
                and num(e["f"].get("subscribed_secs")) >= num(e["f"].get("poll_delay_secs"))]
    rate = "{:.1%}".format(len(missing) / len(eligible)) if eligible else "-"
    print("真漏推（发起时已在线、推送始终没到）{} / {} 场 = {}".format(len(missing), len(eligible), rate))
    for e in missing:
        issues.append("漏推：课程 {} 签到 {}（{}，发起后 {}s 被轮询发现）".format(
            e["f"].get("course_id"), e["f"].get("rollcall_id"), e["f"].get("kind"),
            e["f"].get("poll_delay_secs")))


def report_hot(events, issues):
    section("推送加速")
    starts = [e for e in events if e["msg"] == "推送加速开始"]
    ends = [e for e in events if e["msg"] == "推送加速结束"]
    reached = [e for e in events if e["msg"] == "推送加速：人数达到阈值"]
    leaders = [e for e in events if e["msg"] == "推送加速：领签完成"]
    print("开始 {} 场，结束 {} 场".format(len(starts), len(ends)))
    reasons = {}
    for e in ends:
        r = e["f"].get("reason", "?")
        reasons[r] = reasons.get(r, 0) + 1
    print("结束原因：" + "，".join("{} {}".format(k, v) for k, v in reasons.items()))
    print("推送→人数过阈值(秒)  " + describe([num(e["f"].get("since_push_secs")) for e in reached]))
    print("领签耗时(秒)  " + describe([num(e["f"].get("leader_secs")) for e in leaders]))
    print("推送→领签完成(秒)  " + describe([num(e["f"].get("since_push_secs")) for e in leaders]))
    print("每场加速时长(秒)  " + describe([num(e["f"].get("elapsed_secs")) for e in ends]))
    print("每场进度查询数  " + describe([num(e["f"].get("probes")) for e in ends]))
    print("每场单人最多查询数  " + describe([num(e["f"].get("max_probes_per_user")) for e in ends]))

    reached_ids = {e["f"].get("rollcall_id") for e in reached}
    for e in ends:
        f = e["f"]
        if f.get("reason") == "超时":
            issues.append("加速超时：签到 {}（{}）5 分钟都没结束——检查签到结束后是否还留在列表里".format(
                f.get("rollcall_id"), f.get("kind")))
        if (num(f.get("max_probes_per_user")) or 0) > PROBE_ALERT:
            issues.append("单人查询过多：签到 {} 单人 {} 次（共 {} 次 / {} 人）".format(
                f.get("rollcall_id"), f.get("max_probes_per_user"), f.get("probes"), f.get("probe_users")))
        if f.get("reason") == "签到列表里已经没有了" and f.get("rollcall_id") not in reached_ids:
            issues.append("签到 {}（{}）直到结束人数都没过阈值，加速 {}s".format(
                f.get("rollcall_id"), f.get("kind"), f.get("elapsed_secs")))
    end_ids = {e["f"].get("rollcall_id") for e in ends}
    for e in starts:
        if e["f"].get("rollcall_id") not in end_ids:
            print("  仍在加速：签到 {}（{} 开始）".format(e["f"].get("rollcall_id"), e["ts"]))


def report_errors(events, issues):
    section("签到与任务告警")
    keys = ["定时签到失败", "定时签到失败（会话正常，不重试）", "领签较慢，不再等待，其余人各自尝试",
            "领签任务异常退出", "任务运行失败，准备重试...", "哨兵轮询签到失败"]
    for k in keys:
        hits = [e for e in events if e["msg"] == k]
        if hits:
            print("{:>4} × {}".format(len(hits), k))
            if k != "哨兵轮询签到失败":
                issues.append("{} {} 次（最近一次 {}）".format(k, len(hits), hits[-1]["ts"]))
    panics = [e for e in events if "panicked" in e["msg"]]
    if panics:
        issues.append("出现 panic {} 次".format(len(panics)))


def report_perf(days, issues):
    section("性能（perf_sampler 每 30 秒一次）")
    rows = []
    for day in days:
        path = os.path.join(STATS_DIR, "perf-{}.csv".format(day))
        if os.path.exists(path):
            with open(path) as f:
                rows += list(csv.DictReader(f))
    if len(rows) < 2:
        print("采样不足")
        return
    hz = os.sysconf("SC_CLK_TCK")
    cpu = []
    for a, b in zip(rows, rows[1:]):
        if a["pid"] != b["pid"]:
            continue  # 中间重启过
        dt_s = float(b["epoch"]) - float(a["epoch"])
        if dt_s > 0:
            cpu.append((int(b["cpu_ticks"]) - int(a["cpu_ticks"])) / hz / dt_s * 100)
    rss = [int(r["rss_kb"]) / 1024 for r in rows]
    print("常驻内存(MB)  " + describe(rss))
    print("CPU(%，单核)  " + describe(cpu))
    print("线程数  " + describe([float(r["threads"]) for r in rows]))
    print("文件句柄  " + describe([float(r["fds"]) for r in rows]))
    print("JPush 连接数  " + describe([float(r["jpush_conns"]) for r in rows]))
    print("学校代理连接数  " + describe([float(r["proxy_conns"]) for r in rows]))
    restarts = sum(1 for a, b in zip(rows, rows[1:]) if a["pid"] != b["pid"])
    if restarts:
        issues.append("采样期间进程重启 {} 次".format(restarts))
    if rss and rss[-1] > 1.5 * statistics.median(rss):
        issues.append("内存末值 {:.0f}MB 明显高于中位数 {:.0f}MB，留意是否泄漏".format(
            rss[-1], statistics.median(rss)))


def main():
    today = dt.date.today()
    ap = argparse.ArgumentParser()
    ap.add_argument("--since", default=today.strftime("%Y-%m-%d 00:00"))
    ap.add_argument("--until", default="")
    args = ap.parse_args()

    start = dt.datetime.strptime(args.since[:10], "%Y-%m-%d").date()
    end = dt.datetime.strptime(args.until[:10], "%Y-%m-%d").date() if args.until else today
    days = [(start + dt.timedelta(d)).strftime("%Y%m%d") for d in range((end - start).days + 1)]

    print("统计区间 {} ~ {}".format(args.since, args.until or "现在"))
    events = read_journal(args.since, args.until)
    issues = []
    late = report_jpush(events, issues)
    report_compare(events, late, issues)
    report_hot(events, issues)
    report_errors(events, issues)
    report_perf(days, issues)

    section("疑点")
    if not issues:
        print("无")
    for i in issues:
        print("- " + i)


if __name__ == "__main__":
    sys.exit(main())
