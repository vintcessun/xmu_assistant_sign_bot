#!/usr/bin/env bash
# 每 30 秒记一次机器人进程的资源占用，按天写 CSV；每小时顺带生成一份当天的 jpush_report。
# 由 xmu-bot-stats.service 常驻运行。输出在 /root/bot/data/stats/。
set -u

SERVICE=xmu-assistant-bot
DIR=/root/bot/data/stats
REPORT=/root/bot/stats/jpush_report.py
INTERVAL=30
KEEP_DAYS=30

mkdir -p "$DIR"
last_report_hour=""

while true; do
    day=$(date +%Y%m%d)
    csv="$DIR/perf-$day.csv"
    [ -f "$csv" ] || echo "epoch,pid,rss_kb,threads,fds,cpu_ticks,jpush_conns,proxy_conns,tcp_conns" > "$csv"

    pid=$(systemctl show "$SERVICE" -p MainPID --value)
    if [ -n "$pid" ] && [ "$pid" != "0" ] && [ -r "/proc/$pid/stat" ]; then
        rss=$(awk '/^VmRSS:/ {print $2}' "/proc/$pid/status")
        threads=$(awk '/^Threads:/ {print $2}' "/proc/$pid/status")
        fds=$(ls "/proc/$pid/fd" 2>/dev/null | wc -l)
        # utime + stime（第 14、15 列；comm 不含空格，直接按空格切）
        cpu=$(awk '{print $14 + $15}' "/proc/$pid/stat")
        conns=$(ss -tnpH state established 2>/dev/null | grep "pid=$pid,")
        jpush=$(printf '%s\n' "$conns" | awk '$4 ~ /:700[0-9]$/' | grep -c . )
        proxy=$(printf '%s\n' "$conns" | awk '$4 ~ /^127\.0\.0\.1:1080$/' | grep -c . )
        tcp=$(printf '%s\n' "$conns" | grep -c . )
        echo "$(date +%s),$pid,$rss,$threads,$fds,$cpu,$jpush,$proxy,$tcp" >> "$csv"
    fi

    hour=$(date +%Y%m%d%H)
    if [ "$hour" != "$last_report_hour" ]; then
        last_report_hour=$hour
        python3 "$REPORT" > "$DIR/report-$day.txt" 2>&1
        find "$DIR" -name 'perf-*.csv' -mtime +$KEEP_DAYS -delete
        find "$DIR" -name 'report-*.txt' -mtime +$KEEP_DAYS -delete
    fi

    sleep "$INTERVAL"
done
