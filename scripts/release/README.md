# NeoSerial 发布操作

`main` 负责发布入口和 Tauri，`dev/gpui` 负责原生程序。两条线保持独立。先让两个分支的改动分别到达远端，再从 GitHub Actions 选择 **NeoSerial dual release**，运行分支选 `main`。

| 目的 | 入口 | 示例 | 效果 |
| --- | --- | --- | --- |
| GPUI 试用 | `gpui` | `0.4.0-beta.1` 或 `0.4.0-rc.1` | 创建 `gpui-v…` 预发布，仅更新试用清单 |
| 联合正式发布 | `both` | `0.4.0` | 以本次 main 提交为 `v0.4.0`，同一 Release 发布两个客户端 |
| GPUI 单独修复 | `gpui` | `0.4.1` | 创建 `gpui-v0.4.1`，保留仓库 Latest 给 Tauri |
| Tauri 单独修复 | 现有 Release 工作流 | `v0.4.2` | 先在 main 按原流程更新源码版本和发布说明，再推送对应标签 |

## 第一次配置

在安装过依赖的 main 工作目录运行 `npm run tauri -- signer generate -w "$HOME/neoserial-gpui.key"`，按提示设置密码。独立备份这对密钥。原生版沿用项目锁定的 CLI 产生 Minisign 格式签名，和 Tauri 使用不同的密钥对。

在仓库 Actions secrets 中配置下列值，粘贴文件内容，不要再次 Base64 编码。不要把私钥放入源码或附件。

| Secret | 内容 |
| --- | --- |
| `NEOSERIAL_GPUI_UPDATE_PUBKEY` | `neoserial-gpui.key.pub` 全文 |
| `GPUI_MINISIGN_SECRET_KEY` | `neoserial-gpui.key` 全文 |
| `GPUI_MINISIGN_PASSWORD` | 创建 GPUI 密钥时设置的密码 |
| `TAURI_SIGNING_PRIVATE_KEY` 和 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | 沿用 Tauri 现有配置 |

镜像沿用 `SERVER_SSH_KEY_B64`、`MIRROR_HOST`、`MIRROR_USER`、`MIRROR_PATH`。全部留空可关闭镜像。发布任务需要有权创建 Release 和写入 `gpui-updates` 分支。请限制 main 和 dev/gpui 的写权限，两者都是发布的可信源码。

## 发布与检查

1. 输入不带 v 的版本号和应用内更新说明。GitHub Release 优先使用 `scripts/release/notes/<标签>.md` 作为正文，缺少该文件时使用输入的更新说明。默认不勾选 **publish**，两条线使用真实签名生成 Actions 附件，检查包名、更新清单、版本和摘要。试跑不会上传到公开 Release、推送清单或连接镜像。
2. 确认需要发布时在相同分支、相同版本重新运行并勾选 **publish**。新一轮会重新取分支提交并构建，期间应避免改动两条分支。请勿提前手工打联合标签。
3. 工作流固定本次 main 和 dev/gpui 的提交，在临时副本同步应用版本与本地包锁文件，保留第三方依赖版本。源码版本不回写。Release 说明记录构建提交。Tauri 独立发布时应以最近的正式标签为基准递增。
4. 检查发布页附件和镜像。Tauri 安装版读取 `latest.json`，GPUI 安装版和免安装版读取 `gpui-updates` 分支的 `latest-gpui.json` 或 `latest-gpui-preview.json`，国内镜像使用同名文件。GPUI 预发布的 Release 附件也叫 `latest-gpui.json`，只有发到试用通道时改名。正式版会让较旧的试用版转正，并保留已经领先的试用通道。
5. 如已公开发布但同步失败，先核对已发布的版本、签名和 SHA-256。保留原标签及产物，使用同一次运行的附件补同步缺失的清单或镜像。镜像先上传对应 exe，再把清单中的 URL 改成镜像地址。不可将旧清单覆盖到已有更高版本的通道。

GPUI 正式版按 `NEOSERIAL_GPUI_DATA`、同级 `neoserial-gpui.portable` 标记对应的 `data-gpui`、`%LOCALAPPDATA%\neoserial-gpui` 的顺序选目录。开发版、Tauri 和正式版使用独立的配置和 MCP 注册表。

## GPUI 的两种 Windows 包

`gpui` 和 `both` 都会输出安装包、免安装程序、各自的 `.sig` 和一份 `latest-gpui.json`。两个 exe 共用原有的 GPUI 更新密钥，签名覆盖各自的文件内容和文件名。无需增加 Secrets。这里的签名用于应用内更新，Windows Authenticode 证书需另行配置。

| 文件 | 更新目标 | 升级动作 |
| --- | --- | --- |
| `NeoSerial-GPUI_<版本>_x64-setup.exe` | `windows-x86_64-nsis` | 验签后启动 NSIS，等待旧进程退出，覆盖原目录并重启 |
| `NeoSerial-GPUI_<版本>_x64-portable.exe` | `windows-x86_64` | 直接替换便携 exe，保留已有 beta.1 的更新入口 |

安装版默认安装到 `%LOCALAPPDATA%\Programs\NeoSerial GPUI`，创建当前用户的开始菜单快捷方式和 Windows 卸载项。手动安装或卸载前请从托盘退出程序。卸载保留用户配置和日志。两种 GPUI 包默认使用同一个 GPUI 数据目录和单实例。已有免安装用户如要切到安装版，手动运行一次安装包即可。曾使用独立便携数据目录的用户需自行保留或迁移原数据。

安装版通过同目录的 `neoserial-gpui.exe` 和 `Uninstall-NeoSerial-GPUI.exe` 识别，请不要改名或单独移动。两种包各自选取对应清单条目，缺少某一类型时不会改用另一种。试跑时可在设置的关于页核对当前版本及安装方式。

## 本地检查

在 main 根目录使用 Python 3.11 或更新版本运行 `python -B -m unittest discover -s scripts/release -v`。版本写入脚本只供 CI 或临时副本使用。在 GPUI 分支运行 `cargo test -p neoserial-gpui --features gpui-release --lib --test startup --locked` 可验证正式版身份与路径隔离。

在 `dev/gpui` 的 Windows 工作目录安装 NSIS 3，或使用已有 Tauri 缓存中的 `makensis.exe`。以下命令可验证安装、占用时保护、升级和卸载，并构建本地未签名安装包。构建时设置 `NEOSERIAL_GPUI_UPDATE_PUBKEY` 才会启用正式更新检查。

```powershell
python -B packaging/windows/test_installer.py -v
cargo build -p neoserial-gpui --features gpui-release --release --locked
$exe = Get-Item target/release/neoserial-gpui.exe
python -B packaging/windows/build_nsis.py $exe.VersionInfo.ProductVersion $exe.FullName target/nsis
```
