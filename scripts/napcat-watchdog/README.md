# NapCat 外部看门狗

背景：2026-11-02 中午 QQ/NapCat 接收链路约 20 分钟无进展；进程和 WebSocket 仍存活，单独重启 Rust bot 无效，重启 NapCat 后积压消息到达。同期 Xvfb 多次报 `Maximum number of clients reached`，但重启前未保留客户端占用现场，不能认定这是唯一直接根因。

NapCat 4.18.9 的 `get_status` 使用内存中的 `selfInfo.online`，`good` 写死为 true，不是端到端探活。`Restart=always` 只处理服务退出，不判断业务是否可用。

## 判据与限制

- 每轮向已有、带原有认证的本机 HTTP 接口请求 `get_status`；在线时再请求 `get_robot_uin_range`，各自超时 8 秒。后者经已核对的 4.18.9 源码直接等待 QQ 原生 `RobotService.getRobotUinRange`，可发现 HTTP 正常但原生调用卡住的情况；线上只读试验约 0.07 秒正常返回列表。不发送 QQ 消息，不查询用户档案，不调用学校接口，不记录 token，不继承代理、不跟随重定向。
- 每 30 秒检查一次；同类异常连续 3 次才触发恢复。异常包括状态请求失败/QQ 离线、原生调用失败或超时，以及本服务 Xvfb 的连接数至少 220 **且**本次服务 invocation 最近 120 秒出现连接耗尽错误。
- X 客户端数由 `ss -xnp` 的服务端已建立 Unix socket 端点估计，只统计 NapCat cgroup 的 Xvfb。220 是针对当前 Xorg 默认 256 客户端上限的保守阈值；不是通用配置，若另行设置 `-maxclients` 必须一起调整。不把高连接数单独当成故障。
- 启动后宽限 120 秒；恢复间隔至少 15 分钟，每小时最多 2 次。次数在重启前持久化，即使重启失败也计费。
- 不启动 stopped/failed/activating 服务；恢复前重新核对 PID 和 invocation，并用 `try-restart` 缩小人工停服竞态。
- 配置、权限、命令故障视为检查失败，不重启 QQ。无消息本身不触发恢复。
- **覆盖边界：** 在线标记仍为 true、HTTP 和原生调用均正常且 X 资源不紧张的纯 QQ 接收回调假死，仍可能逃过检查。原生接口正常返回也不是端到端收发消息证明。本措施是有界恢复和资源耗尽预防，不等于已修好 QQ/NapCat 内部 bug。`healthy` 仅代表上述检查通过。
- `KillMode=control-group` 的现有 NapCat unit 会连同 QQ 和 Xvfb 一起清理。Rust bot 的 WebSocket 断开后在进程内重连，不重启签到后台任务；systemd 仍负责真正的 bot 进程退出。**前提是 bot unit 不含指向 NapCat 的 `PartOf` / `Requires` / `BindsTo`；否则 systemd 会先停止 bot，代码重连无法阻止。** 随附 `xmu-assistant-bot.service` 为当前部署的参考模板，使用 `Wants` + `After`；修改现有 unit 时保留本机路径、环境等定制配置。
- 每轮记录 `x_client_owners`：通过 Xvfb 服务端 socket 的 peer inode 匹配客户端进程名/PID，不记录进程参数、凭据或消息内容。归属观察不改变恢复条件；进程退出、权限或采样竞态可能使部分连接标为 `unresolved`。

## 2026-11-14 线上修正与验证

- 移除实际 bot unit 的 `Requires=napcat-qq.service`、`PartOf=napcat-qq.service`，保留启动排序并改为 `Wants`，删除无效的 `Documentation=none`，`daemon-reload` 即生效，无须重启 bot。
- 当时 X 连接为 220，其中 214 归属 QQ 的 `node.mojom.NodeService` 子进程，另 6 为 QQ 主进程/zygote；这是连接持有者证据，不等于确定内部泄漏调用。连续 10 次只读原生探测后连接数仍为 220，不能据此排除长时或条件触发效应。
- 保存重启前 socket/进程身份现场后，21:20:37 受控重启 NapCat；21:20:47 同一个 bot 进程连接 `generation=2`。PID `2643141`、InvocationID 与 11-13 02:56:39 的启动时间不变，之后持续接收群消息、执行 `TimeSignTask`；X 连接回落到 7～8。
- X 连接持续累积的 QQ 原生内部根因尚未修复，不通过强制关闭他人 fd、提高上限或盲改 QQ 二进制伪装解决；继续保留有界恢复与现场记录。

## bot 重连与离线请求

- `/event` 与 `/api` 作为同一连接代际：任一断开即关闭旧代际、失败唤醒未完成的 QQ 请求，再重建两个连接，不退出 bot。
- 连接尝试有超时，失败指数退避（生产默认从 10 秒起，最多 60 秒）。即使启动时 NapCat 不在线，bot 的 Web、签到和课表任务也只初始化一次并继续运行。
- 离线时 QQ API 快速返回错误；在线发送队列有容量限制。旧连接队列不跨代际重放，不自动重试可能已经成功的发消息等请求，避免重复副作用。
- 这不是消息可靠投递：离线时签到结果可能已提交学校，但 QQ 通知失败；当前不会在恢复后补发通知。API 入队即提交发送意图，丢弃 pending/取消等待只取消响应等待，不承诺撤销发送；不要据此自动重试有副作用的操作。每次提交或重试必须使用新的 `Echo::new()`，不能重用旧请求的关联 ID。

## 安装（在目标服务器执行；无需重启当前 QQ/bot）

先将本目录上传到服务器临时目录，再执行：

```sh
install -d -m 700 /var/lib/napcat-watchdog
install -m 644 watchdog.py /root/bot/stats/napcat_watchdog.py
install -m 644 napcat-watchdog.service /etc/systemd/system/napcat-watchdog.service
install -m 644 napcat-watchdog.timer /etc/systemd/system/napcat-watchdog.timer
/usr/bin/python3 -m unittest discover -s . -p 'test_*.py' -v
# 只读检查，不累计失败、不调用重启：
/usr/bin/python3 /root/bot/stats/napcat_watchdog.py
systemd-analyze verify /etc/systemd/system/napcat-watchdog.service /etc/systemd/system/napcat-watchdog.timer
systemctl daemon-reload
systemctl enable --now napcat-watchdog.timer
systemctl start napcat-watchdog.service
```

测试模块与 watchdog.py 应在同目录。线上仅需 watchdog.py；测试代码不被定时器加载。

## 观察、维护与回退

```sh
journalctl -u napcat-watchdog.service -n 20 --no-pager
systemctl list-timers napcat-watchdog.timer
# 当前检查及重启预算（不含用户身份凭据）：
python3 -m json.tool /var/lib/napcat-watchdog/state.json
# 上次触发恢复的观察值：
python3 -m json.tool /var/lib/napcat-watchdog/last-incident.json

# 维护前：先 inhibit，再等正在执行的检查退出；处理完成后删除 inhibit。
touch /run/napcat-watchdog.inhibit
systemctl stop napcat-watchdog.timer
systemctl stop napcat-watchdog.service
# 人工维护……
rm /run/napcat-watchdog.inhibit
systemctl start napcat-watchdog.timer

# 回退：停用看门狗，不停止 QQ/bot。
systemctl disable --now napcat-watchdog.timer
systemctl stop napcat-watchdog.service
```

自动恢复会短暂中断 QQ 消息接口，因此必须保留限额，不做无限重启、不因空闲重启、不全局 kill QQ/Xvfb。重启是否真正恢复由下一轮状态及业务日志判断；不能只凭 `systemctl restart` 退出成功宣称端到端恢复。
