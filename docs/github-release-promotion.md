---
title: GitHub 公开 Release 发布
parent: 技术说明
---

# GitHub 公开 Release 发布

Forgejo 是 NodeLite 唯一源码写入口，GitHub 只接收 `main` 和 tag 的单向 Git 镜像。Forgejo Release 附件和私有 RC 不会随 refs 同步，也不会自动变成公开发布。

公开发布从 GitHub 镜像中的已审核 tag 重新构建，使用 GitHub Actions provenance。流程必须由维护者手动触发，并且只创建 GitHub **draft**；构建通过本身不会将附件公开。

## 操作步骤

1. 在 Forgejo 审核并合入发布源码，创建目标版本 tag。等待 Forgejo 的 `Sync Main and Tags to GitHub` 成功后，在 GitHub 确认 tag 指向预期 commit。
2. 在 GitHub Actions 选择 `Release`，`Run workflow` 的 ref 选择同一个 tag；`tag` 输入填写同一个完整 tag，并勾选 `confirm_public_release`。
3. 工作流验证 ref/tag 一致、运行发布前检查和目标构建，生成 SBOM、SHA256SUMS 和 GitHub artifact attestation，最后创建 draft Release。工作流不会改 Git refs、覆盖现有 Release 或发布私有 Forgejo 附件。
4. 检查 draft 的 tag/source commit、pre-release 标志、全部资产、校验清单和 `provenance.intoto.jsonl`。确认这是获准公开的版本后，再由维护者在 GitHub Release 页面手动发布。
5. 若为 RC，确认 GitHub 标为 prerelease；RC 不应成为 `latest`。稳定版发布后确认 `releases/latest` 指向目标版本。

命令行等价触发示例：

```sh
TAG=vX.Y.Z # 替换为已审核且已镜像的确切 tag
gh workflow run release.yml --repo XiNian-dada/NodeLite --ref "$TAG" \
  -f tag="$TAG" -f confirm_public_release=true
```

触发命令只启动构建，不代表 Release 已公开。任何失败都应保留 draft/日志供检查，不要对已有发布使用覆盖或 clobber。

## 签名 Agent 更新是独立授权

创建公开 GitHub Release 不会自动授权 Agent 安装该版本。签名更新仍需按离线 targets 审批流程更新 `updates/approved/`，提高 metadata version 和 release sequence，并由 GitHub Pages 工作流验证/部署。只有已获 targets 签名授权的资产才可进入 TUF feed；不能用 Release 存在代替签名审批。

私有 Forgejo RC 即使其 Git tag 已镜像到 GitHub，也不能仅因 tag 可见就发布。draft 必须先经人工确认，任何私有版本都不得在 GitHub 点击 Publish。
