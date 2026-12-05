---
layout: default
title: Forgejo 协作与工作流
nav_order: 15
---

# Forgejo 协作与工作流

当前主仓库是 [XiNian-dada/NodeLite](https://akyuu.leeinx.com/XiNian-dada/NodeLite)，为私有仓库；本地 `forgejo` 是唯一源码写入口。GitHub 是单向源码镜像，同时承载面向用户的公开 Release 和签名 Agent 更新站点。源码镜像只传 Git refs，不传 Release 附件。

Forgejo 工作流位于 `.forgejo/workflows/`；GitHub 专属的 Pages 签名续期和公开 Release 构建位于 `.github/workflows/`。Forgejo 15 在 `.forgejo/workflows/` 存在时使用该目录；旧 GitHub CI 工作流仍保存在 `.github/legacy-workflows/`。

| 工作流 | 当前行为 |
| --- | --- |
| CI | Rust fmt、clippy、workspace/MSRV 测试、前端 lint/typecheck/单测、浏览器及真实 Server E2E、fuzz smoke、安装器、依赖审计与 musl 交叉编译 |
| Native macOS Agent CI | 在无头 macOS Intel 客体执行 proto/Agent 单测、Agent clippy、Intel/ARM64 构建与 Intel 实际采集；仅 main push 或手动触发 |
| Coverage | 保留 75% 行覆盖率门槛，保存 XML/HTML 制品；不再上传 Codecov |
| Forgejo Release | 版本 tag 或从对应 tag 手动触发后验证并构建 Linux x86_64/aarch64 musl 的 Server、Agent、Updater、SBOM 和校验清单；上传完整草稿后再发布私有 Forgejo Release |
| Documentation site artifact | 构建 Jekyll 文档，生成 `nodelite-docs-site` 制品中的 `nodelite-docs.tar.gz`；这是 Forgejo 内部制品，不部署公开站点 |
| GitHub Pages | 在 GitHub 上构建文档，并用两个受限 Environment 中的在线签名密钥续期 snapshot/timestamp；将完整站点部署到公开 Pages |
| GitHub Release | 从已经镜像到 GitHub 的指定 tag 手动构建、生成 GitHub provenance 并创建草稿；审核后由维护者手动发布。私有 Forgejo Release 不自动公开 |

`mainland-compiler` 是 Linux amd64 Runner。Rust 作业使用编译机上的 `nodelite-ci:20261113-v2` 专用 Debian 13 镜像（构建源见 `scripts/ci/Dockerfile`），Rust 固定为 1.93.1，最低支持版本为 1.89（修复 SQLite 捆绑库漏洞所需的 rusqlite 0.41 要求），显式限制 Cargo 编译并发为 2。前端依赖仍由现有 pnpm lockfile 固定，Actions 引用固定为完整 commit SHA。制品使用 Forgejo 支持的 v3 协议；musl 交叉编译通过固定版本 cargo-zigbuild 和 Zig 完成，无需向作业开放 Docker socket。

`systemd-acceptance` 使用仓库专属的 `nodelite-systemd` Runner，在现有 DinD 内启动专用 Docker 作业，通过独立 PID/mount/cgroup 命名空间启动真实 systemd。仅该作业增加 `SYS_ADMIN` 和 `NET_ADMIN` 能力，专属 Runner 并发为 1、每个作业 2 CPU/3 GB，普通编译作业不变；不使用 privileged 模式、宿主机挂载或 Docker socket。测试结束后容器由 Runner 回收，失败保留日志。macOS Agent 已恢复为 Linux 交叉编译：同一作业顺序构建 Intel x86_64 和 Apple Silicon ARM64，生成并校验 Mach-O 产物，最低系统目标为 macOS 11。CI 保存 `macos-agent` 制品，Release 包含两份 Agent 与各自 SHA-256。此作业不执行 macOS 单元测试或 launchd 测试。

Forgejo Release 的 `BUILD_INFO.json` 记录 source commit、tag 和仓库，属于构建记录，不是 GitHub OIDC 签名证明。它不会被同步或自动公开。公开 GitHub Release 由 GitHub 工作流从镜像 tag 重新构建并生成 provenance；仅手动触发也只会生成草稿，审核后才公开。安装器和 Server 的默认下载源仍是 GitHub；使用私有 Forgejo Release 需要另外配置下载源与认证。

## 从私有 Release 安装或恢复升级

在 [Forgejo Releases](https://akyuu.leeinx.com/XiNian-dada/NodeLite/releases) 登录后，选择要安装的固定版本。下载同一版本的附件，保持文件名不变，再通过 SSH 将附件传到目标主机上的一个专用目录。目标主机无需配置 Forgejo 凭据。

| 目标 | 所需附件 |
| --- | --- |
| Server（Linux） | `install-server.sh`、`install-server-config.sh`、`install-server-upgrade.sh`、对应架构的 `nodelite-server-*-unknown-linux-musl` |
| Agent（Linux 或 macOS） | `install-agent.sh`、对应平台和架构的 `nodelite-agent-*` |

两个目标均需下载 `SHA256SUMS.txt` 和 `BUILD_INFO.json`。在目标主机切换到附件目录，核对 `BUILD_INFO.json` 的 `tag` 和 `commit` 与 Forgejo Release 一致，再校验所用附件。以下以 Linux x86_64 的 Server 为例：

```sh
grep -E '  (BUILD_INFO\.json|install-server(-config|-upgrade)?\.sh|nodelite-server-x86_64-unknown-linux-musl)$' SHA256SUMS.txt | sha256sum -c -
```

确认每个所需文件都显示 `OK` 后，在该目录启动只监听本机的临时下载服务（需 Python 3）：

```sh
python3 -m http.server 18765 --bind 127.0.0.1
```

保持服务运行，在另一个终端进入同一个附件目录。先升级 Server，确认面板正常后再处理 Agent。将 `tag` 设为此次下载的确切版本：

```sh
tag=v3.1.0-rc.9
source_url=http://127.0.0.1:18765
sudo sh ./install-server.sh --mode upgrade --version "$tag" --base-url "$source_url"
```

全新 Server 使用 `--mode install`。已有自定义配置路径的 Server，请用 `sudo env NODELITE_SERVER_CONFIG_PATH=/绝对路径/server.toml sh ./install-server.sh ...` 指定原路径。已启用 GitHub attestation 强制校验的部署需继续遵循自己的发布验证策略。

普通 Agent 同样先校验 `install-agent.sh` 和对应二进制（macOS 可用 `shasum -a 256 -c -`），再在 Agent 主机上从附件目录启动上述临时下载服务并执行：

```sh
tag=v3.1.0-rc.9
source_url=http://127.0.0.1:18765
sudo sh ./install-agent.sh --mode upgrade --version "$tag" --base-url "$source_url"
```

已有 Agent 会使用原有凭据，自定义部署需继续传入原目录参数。全新 Agent 在面板签发一次性安装命令，将其中的 `--bootstrap-url` 值填入下面的命令。安装器会提示输入一次性安装 Token。

```sh
sudo sh ./install-agent.sh --mode install --version "$tag" --base-url "$source_url" \
  --bootstrap-url 'https://monitor.example.com/install/bootstrap'
```

完成后按 `Ctrl+C` 停止临时下载服务。

已加入签名更新通道的 Agent 仍按本机策略验签和升级。公开签名源位于 GitHub Pages，不由私有 Forgejo 托管。

## 签名 Agent 更新

GitHub Pages 的签名续期流程使用已存在的 `codex/agent-update-state` 状态分支、`updates/github.json` 和受限 GitHub Environments；Forgejo 文档构建不会包含或部署更新元数据。现有 root 和 targets 信任链不得重置。若 Pages timestamp 过期，更新器会拒绝新更新；先检查 `updates/status.json` 和 GitHub Actions 的续期/部署结果，不得勾选 `initialize` 来替代恢复。

源码按 `forgejo.sha` 从 Forgejo API 下载归档，使用同实例的作业 token 和现有 `SOURCE_ARCHIVE_PROXY` 下载路线。编译环境的工具安装不修改 Forgejo 主站容器。

macOS 交叉编译镜像为编译机本地的 `nodelite-macos-cross:20261113-v1`，复用 Rust 1.93.1，固定 cargo-zigbuild 0.24.1 / Zig 0.13.0，并使用本机 Xcode 的 macOS 26.5 SDK。SDK 不进入 Git 或公开镜像仓库。ARM64 产物在当前 Mac 上通过 `--help` 启动检查；这不等同于完整的 macOS 运行测试。

原生 macOS Runner `nodelite-macos` 是仓库专属的 `macos-x64:host` 环境，运行 macOS 14.8.9、SDK 15.2 / clang 16、Rust 1.93.1 与 Node 22.23.2。QEMU/KVM 容器不开放网页或 VNC，只经编译机 loopback SSH 管理；Runner 由 LaunchDaemon 自动启动，无需桌面登录。客体分配 2 vCPU/4 GiB、并发 1，保留系统 Frameworks 以运行真正的 macOS API。Intel 客体不能执行 ARM64 程序，因此 ARM64 仍只验证构建。

Host 作业可以访问专用 CI 账户的持久文件，文件权限不能隔离该账户运行的不可信代码。原生工作流不接收 PR，仅运行受信任的 main push 和手动任务。下载归档仍绑定 `forgejo.sha`，在客体直接访问同一 Forgejo；Cargo 关闭 HTTP 多路复用。每个作业开始前检查至少 6 GiB 空闲，将 target 放在 Runner 临时目录，成功或失败后均清理该次构建输出。SDK、客体磁盘和 Runner 凭据不进入仓库。
