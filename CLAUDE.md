# XMU Assistant Sign Bot 工作区规则

## 更新发布流程（强制）
完成代码功能更新或缺陷修复并验证测试通过后，**立即执行以下全套发布动作**（无需额外等待确认，除非用户明确说明仅修改不部署）：
1. **编译并部署到线上服务器**：
   - 使用 `pwsh -NoProfile -File scripts/build-alinux3.ps1 -SkipImageBuild` 构建 Alibaba Cloud Linux 3 生产二进制；
   - 使用 `pwsh -NoProfile -File scripts/deploy.ps1 -HostName 121.43.244.103 -IdentityFile ~/.ssh/id_ed25519` 上传并重启 `xmu-assistant-bot.service`，确认服务状态为 `active` 且启动日志正常。
2. **提交并推送到 GitHub**：
   - 将相关代码变更按清晰提交说明 `git commit` 并推送 `origin main`；
   - 推送前务必先清理环境变量 `GITHUB_TOKEN` / `GH_TOKEN`（PowerShell：`Remove-Item Env:GITHUB_TOKEN,Env:GH_TOKEN -ErrorAction SilentlyContinue`），避免使用无写权限的 token 触发 403。
