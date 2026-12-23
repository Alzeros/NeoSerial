<p align="center">
  <img src="assets/neoserial_icon_512.png" width="112" alt="NeoSerial 图标">
</p>

<h1 align="center">NeoSerial</h1>

<p align="center">
  面向通信模组与嵌入式开发的 Windows 串口调试工具，内置 MCP 服务，人和 AI agent 共用同一个串口连接。
</p>

<p align="center">
  <a href="https://github.com/Alzeros/NeoSerial/releases/latest"><img src="https://img.shields.io/github/v/release/Alzeros/NeoSerial?color=0F6E56" alt="Release"></a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-0F6E56" alt="Platform">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-0F6E56" alt="License"></a>
</p>

<p align="center">
  简体中文 | <a href="README.en.md">English</a>
</p>

<picture>
  <img src="assets/screenshot.png" alt="NeoSerial 主界面">
</picture>

<sub>截图中的端口与日志为模拟数据。</sub>

## 特性

- **原生 overlapped I/O**：直接调用 Win32 API 收发，USB 驱动缓冲满时发送不会卡住界面，高波特率下也能稳定拼行。
- **一个进程，多个窗口**：每个窗口独立连一个串口，并发收发互不阻塞；可托盘常驻，关掉窗口连接仍在后台运行。
- **AI agent 接入**：内嵌 MCP（Streamable HTTP）服务，Claude Code、Codex、Cursor、VS Code Copilot 等客户端可以列端口、收发、跑脚本、查手册。agent 发的命令会显示在界面上，你手动发的命令 agent 也能读到。
- **快捷指令与脚本序列**：多页签命令表，支持逐行延时、循环运行、拖拽排序，可导入导出 JSON。
- **数据处理工具**：帧构造器（自动计算长度与 CRC/SUM/XOR 校验）、编解码（GBK/UTF-8/UTF-16、Base64、转义文本）、短信 PDU 解析与生成。
- **AT 指令联想**：可对接知识库，在输入框里联想手册中的指令，附带语法、参数表和示例；没有知识库时只用发送历史联想。
- **日常细节**：HEX/ASCII 显示、时间戳、错误关键词高亮、日志搜索、文件发送、日志存盘、CTS/DSR 指示、预设主题、自动更新。

## 下载安装

从 [Releases](https://github.com/Alzeros/NeoSerial/releases/latest) 下载：

| 文件 | 说明 |
|------|------|
| `NeoSerial_<版本>_x64-setup.exe` | NSIS 安装版，**推荐**。支持自动更新；缺少 WebView2 时会联网安装 |
| `NeoSerial_<版本>_x64-portable.exe` | 免安装单文件。需要系统已有 WebView2（Win11 自带） |

想让免安装版把配置也存在自己旁边（不写 `%APPDATA%`），在 exe 同目录放一个空文件 `neoserial.portable`，详见 [配置与数据](#配置与数据)。

NeoSerial 是**单实例**的：再次启动只会把已有窗口拉到前台，不会再起一个进程去抢 COM 口和 MCP 端口。

## 快速上手

1. 在顶部连接栏选端口（悬停可看设备名）、波特率等参数，点 **连接**。
2. 在底部输入框输入命令，回车或点 **发送**。打开 **回车换行** 会自动追加 CRLF；打开 **HEX发送** 则按十六进制发送。
3. 常用命令写进右侧 **快捷指令** 表，可以单行发送，也可以设置次数和间隔批量运行。
4. 标题栏的 **+** 可以再开一个窗口连另一个串口；齿轮按钮打开设置。
5. 想让 AI agent 操作串口，看 [AI agent 接入（MCP）](#ai-agent-接入mcp)。

## 功能

### 切换界面与共享数据（0.4.0 起）

在 **设置 → 关于 → 界面版本** 打开另一版。Windows 安装版可自动检测，未安装或版本过旧时可前往发布页下载。下载后运行对应的 x64 安装包，再点「重新检测」。免安装程序可以直接启动。两个版本独立更新，切换时原程序保持运行，MCP 会话和运行中的串口任务不会转移。

- 连接中、发送文件或执行序列时请等待完成。只有一个普通前台串口且没有自动重连、日志记录时，可选「断开并切换」。保留连接时另一版需要使用其他串口。多串口、后台和 agent 连接请在原界面分别管理。
- 使用标准目录时，两个版本都应升级到 0.4.0 或以上。请先退出旧版再升级。旧版无法同步新版数据。指令和工具编辑停止约 800 毫秒后保存，另一端通常在接下来的 250 毫秒内刷新。修改串口默认值不会重配已连接的设备。
- 首次启动会在共享目录的 *backup/classic* 和 *backup/native* 中分别备份旧数据。同名但有差异的指令页和模板以 GPUI 后缀保留两份。发送历史合并去重，受历史上限约束。其他通用偏好优先采用经典版，知识库优先选有可读取凭据的一方，两边都有时采用经典版。凭据由 Windows DPAPI 加密并绑定地址。切换服务器后请重新填写密钥。
- 两版并发修改不同指令行时自动合并。修改同一行或结构冲突时，保留已写入的版本，将另一份保存到共享目录的 *conflicts* 下，并显示路径。可以通过 **设置 → 通用 → 数据目录 → 共享** 查找备份和副本，核对后从快捷指令面板导入。
- 便携标记和自定义目录默认保持独立。需要共享时，在两边设置同一个绝对路径作为 NEOSERIAL_SHARED_DIR，并确保该路径与两个私有目录互不包含。GPUI 开发配置始终隔离。

### 连接与收发

- 参数：端口、波特率（预设列表可在下拉里直接"添加…"）、数据位 5–8、校验 None/Odd/Even、停止位 1/2、流控 None/软件/硬件。
- 端口下拉带设备友好名（通过 SetupAPI 获取，非 USB 端口也有），列表会去重并统一 COM 大小写。未连接时每 2 秒检测一次热插拔。
- 连接按钮右侧下拉菜单可勾选“自动重连”（默认关闭，仅当前窗口本次运行生效）。勾选只设置连接方式，点击“连接”后才绑定当前端口和参数、开始连接；端口掉线后等待原端口恢复，不存在或被占用时安静重试，不接管其他窗口或 MCP 的连接。自动重连期间，目标端口的读取中断由状态栏显示等待/连接进度，GPUI 版在本次运行的诊断报告中保留最近的异常类型和端口；发送失败等操作错误仍正常提示。手动断开会停止自动重连并保留勾选，需再次点击“连接”才重新生效；取消勾选会停止重连并保留已有连接，关闭窗口会清除该选项。重连不重发指令、不重跑序列或文件发送。
- 端口已被别的窗口连着时，连接按钮下方会出现提示。
- 发送：ASCII / HEX、可选追加 CRLF、**发送 Ctrl-Z**（0x1A，用于短信文本模式结束输入）。
- **中文标点转半角**（设置 → 通用 → 发送处理）：发送前把 `？，：（）` 等转成半角，引号里的内容不动。只作用于输入框和快捷指令，MCP 发送的内容原样透传。
- 文件发送：按 1024 字节分块并显示进度。进度到 100% 表示驱动已收下全部字节，不是指数据只塞进了队列。
- 状态栏：连接状态、Tx/Rx 字节计数（可清零）；硬件流控时显示 CTS/DSR 电平指示灯。

### 日志显示

- ASCII / HEX 切换、时间戳（`HH:MM:SS.mmm`）、行号、方向标签（`Tx/Rx` 或 `发送/接收`）、暂停、清空。
- HEX 视图自适应列宽：按日志区可用宽度自动选择 16/8/4/2/1 字节列；筛选和导出保持固定 16 字节格式，窗口缩放只改变屏幕排版；搜索高亮支持跨显示行映射。
- 文本解码可选 ASCII / UTF-8 / GBK（设置 → 日志 → 编码与跟随），只影响显示。
- 错误关键词高亮：默认 `ERROR`、`FAIL`、`+CME ERROR`、`+CMS ERROR`，可增删。只匹配接收行，不区分大小写，改了不用重连。
- 留存上限按行数（1000–10000，默认 5000）和原始字节数（1–16 MiB，默认 4 MiB）同时控制，超出时从最旧的行开始丢；单条超大记录会替换成占位提示。存盘文件不受影响。
- `Ctrl+F` 搜索日志（`F3` / `Shift+F3` 跳到下一个/上一个）。复制时按行和字段重建文本，软换行不会混进复制内容。
- **复制 AI 引用**：启用 MCP 后，拖选日志、右键点「复制 AI 引用」，粘贴到已接入 NeoSerial 的 Agent。引用包含本次连接和选中序号，可展开前后文或查看 HEX。筛选后的选区按实际选中段读取；超过 12 段时菜单会标明复制整个区间。断开、重连、重启或缓存淘汰后，可用普通「复制」交接界面仍显示的文字。
- **暂停显示与跟随独立**：原有“暂停 / 继续”仍只控制 WebUI 是否追加日志，暂停期间的记录不会在继续后补显，不影响串口收发和文件存盘。“上滚时暂停跟随”（设置 → 日志 → 编码与跟随）默认关闭，上滚不改变跟随状态，新日志仍自动滚到底部；开启后，上滚停止跟随，需手动恢复。搜索和手动停止跟随不受该开关影响；“回到最新”显示新增条数并恢复跟随，不会解除暂停。缓存淘汰时提示，阅读中的存续记录尽量保持原位置。
- **筛选 / 工具**（默认关闭，启用后默认收起）：按发送/接收、错误、包含和排除关键词组合筛选（不区分大小写、字面匹配），可跳转上一个/下一个错误；筛选只影响视图，不删除缓存或修改存盘。
- **主界面功能区**（设置 → 通用）：可独立隐藏日志筛选工具、文件发送 / 日志保存区，连同折叠标题栏一起移除以释放空间。日志筛选工具默认关闭，文件发送 / 日志保存区默认显示，已保存的选择保持不变；通过应用 / 保存生效并持久化。隐藏筛选工具会清除筛选条件、退出记录选择，但不影响接收、搜索、暂停和跟随；隐藏底部区域不会停止已开始的文件发送或日志存盘，也不禁用 MCP 对应能力。
- 开启“选择记录”可选择最多两条记录，查看真实时间戳的时间差；旧记录缺少时间戳时显示不可用。人工标记附在选中首条或最新记录上，仅当前窗口缓存有效，清空或记录淘汰后移除，不会向设备发送内容。
- **片段复制 / 导出 TXT**：有选择时导出选中范围及前后各 10 条原始上下文（可调 0–1000，包含被筛选隐藏的记录）；未选择时导出当前筛选结果。片段附带时间、方向、当前窗口串口设置和标记；历史可能跨连接，设置不代表每条历史记录产生时的设备参数。导出使用保存对话框选定的文件，独立于串口连续存盘。
- 字体（英文等宽字体与中文字体分别设置）、字号、行高可调，实时预览。

片段复制和文件导出均限制为 32 MiB UTF-8 文本，超出时提示缩小范围，不改变现有文件。

连接、发送、快捷序列、配置加载/保存和文件日志等操作失败时，窗口会显示可关闭、可复制详情的非模态提示；不会自动重发命令。“提交发送”不代表设备已经执行或返回成功。

### 日志存盘

- 新建覆盖或续写同一文件，可选是否记录发送内容。
- 不可打印字节转成 `\xHH` 写入；默认存到缓存目录下的 `logs\`。
- GPUI 版按串口独立保存。选择端口和路径后即可开始记录，默认文件名含端口号和时间。多个端口同时记录时请使用不同文件。
- 连接前可以开始记录，切换选中的端口会停止原端口的预先记录。自动重连会续写原文件，手动断开会停止记录。保留在后台的连接会继续记录，重新接管后可在新窗口中停止。

### 应用诊断（Rust + GPUI）

在 **设置 → 关于 → 导出诊断日志** 或托盘右键 **导出诊断文件** 中选择保存位置。确认后生成本地 JSON 报告，包含系统与显卡信息、显示器、必要设置、串口连接和收发计数、MCP 服务状态，以及最近的异常和崩溃记录。

- 运行中只在内存保留最近 16 条关键异常。遇到问题时，请尽量在重启前导出。崩溃时会尝试将 Rust panic 堆栈或 Windows 异常信息写入缓存目录下的 `diagnostics\panics\`，最多保留 20 份 JSON。
- 报告不读取串口收发正文、MCP 调用记录、凭据或旧版轮转日志。不会自动上传。异常文本可能含业务信息，分享前请检查。

### 前端诊断日志（仅 Tauri 版）

默认持续采集，无需事先开启诊断模式。在 **设置 → 关于 → 导出诊断日志** 保存 JSON，反馈时附上发生时间和现象描述，供开发者或 AI 排查。导出包含脱敏后的界面记录和事件日志。后台模式还可通过托盘右键 **导出诊断文件** 使用原生对话框导出，不依赖设置页面；重启后此前已保存的内容仍可导出。

- **自动覆盖新界面**：从统一入口记录 DOM 的新增、删除、显隐、样式和尺寸变化，以及鼠标、控件操作和滚动。新增控件不需要专门加记录代码；每个窗口独立标识，操作与回放节点关联。周期性生成完整检查点，避免旧记录淘汰后只剩无法回放的增量。
- **统一通信记录**：Tauri 公共入口覆盖应用命令、插件、事件订阅和接收，记录请求编号、参数/结果结构、耗时、错误及超过 5 秒的等待。高频接收保留样本和总数/耗时摘要；还观察 fetch、XHR、WebSocket、EventSource 的生命周期，以及 Worker 启动/异常。通信正文、凭据和串口原文不进入这些结构摘要。
- **状态与性能**：自动采样共享 store 的导出对象，新导出对象也会进入状态清单；记录布尔、数值、结构和不含原文的字符串标识变化。保留异常堆栈、Promise 拒绝、资源错误、窗口尺寸/缩放、构建标识和运行环境；支持时记录超过 200ms 的主线程任务和 JS 堆内存摘要。
- **独立原生观察**：Rust 接收每 2 秒的页面心跳，观察未启动、停止上报及恢复；窗口生命周期变化会触发原生可见性、焦点、最小化、位置/尺寸/显示器范围采样。Windows 另接 WebView2 的导航结果、渲染进程无响应/退出、GPU/浏览器进程故障通知，保存故障码、实际运行时版本和转储目录；浏览器异常、错误控制台和资源错误通过内部协议通知传给 Rust，页面采集器未完成启动时也能观察。心跳缺失本身不等于引擎故障，系统休眠、调度和 IPC 阻塞也可能造成缺失。
- **隐私与边界**：构建时自动识别模板中的固定标签并保留可读文字；输入和动态业务文字脱敏，串口日志区域、iframe 内容、Canvas 和音视频内容不进入界面回放。回放重建 DOM，不执行原应用的命令，也不代表 GPU 实际显示的像素。闭包内的任意局部变量、每条 JS/Rust 指令及完整进程内存不在记录范围；原生转储文件仅记录位置，不自动打包。控制台和异常文本仍可能含业务信息，分享前请确认。
- **有界保存并标明缺失**：事件日志最多 8 × 4 MiB，界面回放共享 64 MiB 配额，按完整检查点片段淘汰。常规记录每秒提交，真实输入在处理函数前直接提交原生侧。队列限额、过大检查点、录制异常和不完整文件会留下缺失/降级记录；突然退出仍可能丢失尚未落盘的内容。全部仅存本机缓存目录 `diagnostics\`，不自动上传。

### 快捷指令与脚本序列

- 结构为"模块 → 页签 → 命令行"。每行可设置：启用、命令、Hex、回车、延时（ms）、注释；有注释时，注释显示在该行的发送按钮上。
- 单行发送（在命令框按回车也行）、表头一键全选/取消、**调整顺序** 模式下拖拽排序、右键菜单（重命名/删除页签、编辑注释、删除行）。
- 批量运行：设置次数和轮间隔，显示进度和待发送条数，可随时停止；端口断开时自动中止，并记录停在哪一行。
- 自动保存；也可以 **另存为** / **加载** JSON。编辑区的字号、行高、字体可调（设置 → 扩展 → 快捷指令）。

### 数据处理

右侧 **数据处理** 页签里有三个工具，可以在设置里单独隐藏：

- **帧构造器**：固定四段 `[帧头][长度][数据][校验]`。
  - 长度字段可选 无 / 1 字节 / 2 字节，支持大小端，覆盖范围可选数据 / 数据+校验 / 整帧。
  - 数据来源：手动输入、随机字符（可勾选字符类型并设最少数量）、随机字节、全 00、全 FF、递增、自定义循环。
  - 校验：CRC16（Modbus / CCITT-FALSE / XModem / ARC）、CRC32、SUM8、XOR8，可选是否把帧头、长度纳入计算。
  - 实时预览（Hex/文本双模式），可复制（复制内容跟随预览模式）、填入发送框或存为模板。单帧上限 64 KiB。
- **编解码**：文本 ⇄ Hex、Base64 编解码、转义文本 ⇄ Hex（`\r \n \t \0 \xHH` 等）。编码可选 UTF-8 / GBK / UTF-16LE / UTF-16BE，GBK 由原生层处理。
- **短信**：
  - 解析 PDU：支持 `+CMGR` / `+CMT` / `+CMGL` 的返回内容，可粘贴多段长短信合并解析。
  - 生成 PDU：编码可选 GSM 7-bit / UCS-2 / 自动，支持短信中心地址、有效期和长短信拆分（最多 255 段），同时给出 `AT+CMGS=<长度>`。

### 指令联想与指令查询

需要一个提供"手册 AT 指令索引"的知识库服务（HTTP 接口 `GET /api/v1/commands/documents`、`GET /api/v1/commands?document_id=&page=&page_size=`，鉴权头为 `X-API-Key`）。没配置时，联想只用发送历史。

- **配置**：设置 → 扩展 → 指令联想，填写服务地址和 API Key，点 **刷新指令库**。指令会缓存到本地，可以设为启动时自动刷新。
  - API Key 用 DPAPI 加密存放，不会写进 `settings.json`。
  - 刷新是增量的：手册的 `updated_at` 和条数都没变就沿用缓存。单本手册可以强制刷新。
  - 手册按知识库里的分组折叠显示，可以勾选哪些手册参与联想。
- **输入框联想**：默认去掉 `AT+` 前缀后输入满 2 个字符就弹出候选，门槛可调。匹配不区分大小写，输入 `csq` 也能命中 `AT+CSQ`，中文名也能搜。
  - 候选附带中文名、语法、参数表、示例、来源手册和页码。同名指令在多本手册里时合并成一条，可以切换查看各本的版本。
  - 发送历史按前缀匹配，排在手册候选前面。两者各自限量（默认手册 20 条、历史 10 条），互不挤占。
  - 键盘：`↑` 进入列表并选中最佳候选，继续 `↑` 向上翻，`↓` 往回；`Tab` 或高亮状态下回车只填入、不发送；`Esc` 收起。没有高亮时回车照常发送。输入框为空时按 `↑` 可以翻看发送历史。
- **指令查询页签**：在右侧面板独立模糊搜索手册指令，可以用键盘浏览，点示例行就填进输入框。

### 多窗口与后台运行

- 点标题栏的 **+** 开新窗口。所有窗口地位相同，没有"主窗口"：连接不属于某个窗口，窗口只是连接的视图。
- agent 建立的连接、或者窗口关掉后留下的连接，会在 **+** 上显示红点。悬停可以看到这些连接，点一下就开窗口接上，并回填历史日志。
- **托盘常驻**（设置 → 通用 → 后台与退出，默认关）：
  - **开启**：关窗口不断开连接，后台继续收发、存日志、跑序列；关掉所有窗口后应用留在托盘，MCP 照常可用。托盘菜单可以新建窗口、打开或切换到某个连接、退出。
  - **关闭**时，关闭窗口会释放该窗口建立的串口，并将 agent 建立的串口交还给 agent。关闭最后一个窗口会退出应用。
  - GPUI 的 MCP 服务运行时，首次关闭最后一个窗口会询问是否开启后台运行。选择「仍然退出」后会记住该选择，取消则下次再问。如果 agent 建立的串口仍在线，退出前仍会确认。
  - **设置 → 扩展 → MCP 服务 → 关闭窗口后保持 MCP 服务运行** 与「托盘常驻」共用同一设置。应用或保存后生效。

### 外观

- 4 套预设主题（3 浅 1 深），点击即可预览。GPUI 版仍能加载旧配置中的自定义配色。应用预设后会保留旧配色数据，但不能在界面中切回。主题编辑器和主题文件导入导出仅在 Tauri 版提供。
- 无边框窗口与自定义标题栏（新窗口、置顶、折叠右侧面板、设置），自定义右键菜单与下拉框。

### 自动更新

- 默认开启自动检查（每天最多一次，可在设置 → 关于里关闭）。有新版本时标题栏版本号旁会出现提示，可以稍后提醒（7 天）或忽略该版本，也可以在设置 → 关于里手动检查。
- 更新检查优先使用 GitHub Releases，备用源为自建镜像 `dl.neo.loc.cc`。更新包经 minisign 签名校验，安装后自动重启。

### 快捷键

| 按键 | 作用 |
|------|------|
| `Enter` | 发送（联想列表有高亮时改为填入） |
| `↑` / `↓` / `Tab` / `Esc` | 联想列表导航 / 填入 / 收起；输入框为空时 `↑` 打开发送历史 |
| `Ctrl+F`，`F3` / `Shift+F3` | 搜索日志，跳到下一个/上一个匹配 |
| `Ctrl+A` | 只全选当前聚焦的区域（日志区、MCP 记录、指令详情） |

## AI agent 接入（MCP）

MCP 服务使用本机 Streamable HTTP。串口由 NeoSerial 持有，用户和 agent 可以操作同一条连接。

| 版本 | 建议的客户端配置名 | 默认地址 |
| --- | --- | --- |
| GPUI | `neoserial-gpui` | `http://127.0.0.1:34694/mcp` |
| Tauri | `neoserial` | `http://127.0.0.1:34594/mcp` |

旧版 GPUI 的首选端口若为 `34594`，升级后首次启动会改为 `34694`，其他自定义端口保留。需要原端口时可在设置中改回。端口被占用时，服务会向上顺延。**已有客户端需手动更新 GPUI 地址**，请以设置页显示的实际地址为准。下面的示例用于 GPUI。

### 添加到客户端

最简单的方式是用 **设置 → 扩展 → MCP 服务** 里的接入向导：选客户端和生效范围，复制命令或配置，再用"本机服务自检"确认服务正常。下面是用户级配置的写法（端口以设置页显示的为准）：

<details>
<summary>Claude Code</summary>

```bash
claude mcp add --scope user --transport http neoserial-gpui http://127.0.0.1:34694/mcp
```
</details>

<details>
<summary>Codex</summary>

```bash
codex mcp add neoserial-gpui --url http://127.0.0.1:34694/mcp
```

或者合并进 `~/.codex/config.toml`：

```toml
[mcp_servers.neoserial-gpui]
url = "http://127.0.0.1:34694/mcp"
```
</details>

<details>
<summary>Cursor（<code>~/.cursor/mcp.json</code>）</summary>

```json
{ "mcpServers": { "neoserial-gpui": { "url": "http://127.0.0.1:34694/mcp" } } }
```
</details>

<details>
<summary>VS Code Copilot（<code>.vscode/mcp.json</code> 或用户配置）</summary>

```json
{ "servers": { "neoserial-gpui": { "type": "http", "url": "http://127.0.0.1:34694/mcp" } } }
```
</details>

其他客户端：传输方式选 Streamable HTTP，名称填 `neoserial-gpui`，URL 填上面的地址。

配好后可以在客户端里发这句话来验证：

> 请调用 neoserial-gpui 的 list_ports，列出可用串口。只读取端口列表，不要连接串口，不要发送数据；如果工具不可用，请说明，不要猜测结果。

右侧 **MCP 日志** 页签会实时显示 agent 的每次工具调用（工具名、参数、成败、耗时）。

底部 **AI/MCP 活动摘要**仅在扩展设置启用 MCP 服务时显示；关闭服务设置后，摘要整体隐藏并停止状态刷新。启用时显示服务未运行、执行中的工具及用时/并发数，或最近一次调用结果。摘要按当前窗口已连接、绑定或选中的串口隔离；未选串口时只显示明确标注的“应用级”操作，不混入其他串口活动。MCP 日志页签开启时，点击摘要打开现有日志并展开侧栏；仅关闭日志页签时，摘要仍显示，点击仅前往“设置 → 扩展 → MCP 服务”，不会强制显示页签或修改保存的设置。

这里只观察 MCP 调用，不改变共享权限，不表示 AI 独占控制、客户端在线或正在思考。“发送已提交”不代表设备执行成功；启动序列调用完成后，后台序列仍可能运行。调用完成、失败或取消后清除执行中状态；清空 MCP 日志只清历史，不停止正在执行的调用。活动仅保留在内存中，最近结果最多保存 64 个端口/应用级作用域；事件实时更新，并每 5 秒及窗口获得焦点时校准快照，查询失败显示“状态暂不可用”。

### 工具（21 个）

工具执行结果返回 `{ ok: bool, ... }`，`ok=false` 时 `error` 字段给出中文原因，并标记 `isError=true`；成功结果为 `isError=false`。文本 JSON 与 `structuredContent` 内容一致。参数结构错误（如缺少必填字段、字段类型错误）和未知工具名返回 JSON-RPC `-32602` 错误，不包含工具 `result`。

| 工具 | 说明 |
|------|------|
| `list_ports` | 列出可用串口 |
| `connect` / `disconnect` | 连接 / 断开。端口已被 GUI 或之前的连接占用时直接复用，返回 `reused`、实际 `baud` 和 `owner`（gui / agent） |
| `get_status` | 连接状态、收发字节数、当前序号；硬件流控时附带 `cts` / `dsr` |
| `send` | 只发送，不读响应 |
| `send_and_read` | 发送并读取 Rx。默认等待静默间隙，传入 `expect` 后改为总超时，任一条件命中立即返回 |
| `wait_for` | 只读等待 Rx 条件。可用 `since_seq` 先扫描已到达的 URC，再等新行；命中后的 `seq1` 可用于续读 |
| `search_history` | 在当前连接中按关键词、正则或 HEX 检索，支持排噪、前后文和分页 |
| `get_history_since` | 拉取某序号之后的收发历史（带方向、`ts` / `ts_ms` 时间戳），被截断时可以续读，不会丢行 |
| `reset_stats` | 清零收发字节统计 |
| `send_file` | 发送文件，二进制安全，用于固件烧录；阻塞到全部写完才返回 |
| `start_logging` / `stop_logging` | 按端口开始 / 停止存盘。GPUI 版多连接或预先记录时启动需传 `port`，同时记录多个端口时停止也需传 `port` |
| `sequence_run` / `sequence_stop` / `get_sequence_status` | 脚本序列：批量命令 + 循环 + 延时，可以轮询进度 |
| `get_settings` / `save_settings` | 读写配置 |
| `kb_search` / `kb_get` / `kb_manuals` | 查本地缓存的手册 AT 指令：搜索、取完整记录（语法/参数/示例）、列手册。不请求知识库，不消耗配额 |

### agent 使用约定

- **读取 AI 引用**：首次查询、逐段读取、续页和扩展上下文都携带剪贴板中的 `expected_conn_id`。引用失效时请用户重新复制。某页 `dropped=true` 表示待查范围已有缺口，分析时需注明。
- **异步回包**：用 `send_and_read(port="COM5", text="AT", expect=["^OK$","^ERROR$"], regex=true, timeout_ms=3000)` 等待一整行终结符。若先发送再单独等 URC，先记下 `get_status(port).seq`，再发送，把该值交给 `wait_for.since_seq`，这样发送后立即到达的行也能被匹配。
- **长日志**：用 `search_history(port="COM5", query="ERROR", context_lines=2)` 同时查看报错和邻近的 Tx。结果中 `dropped` 表示查询范围曾被淘汰，`text_truncated` 标记超长行片段。翻页时使用返回的 `next_since_seq` 或 `next_until_seq`。
- **发现实例**时，GPUI 请读取其数据目录内的 `mcp-registry.json`，默认位于 `%LOCALAPPDATA%\neoserial-gpui`。Tauri 使用 `%APPDATA%\neoserial\mcp-registry.json`。取最近 30 秒有心跳的条目，用 `port` 获取实际监听端口，`connections` 列出该实例的串口与波特率。
- **波特率不一致会报错**：`connect` 已连着的端口时，如果请求的波特率和现有连接不同会直接报错，不会悄悄沿用旧值。要改波特率得先 `disconnect`，这会断开用户正在用的连接，应先征得用户同意。
- **重连**：`disconnect` 后立即 `connect` 同一端口，极少数情况下驱动还没释放，会提示"端口被占用"，等 0.5–1 秒重试即可。
- **枚举参数**（`ending`、`data_bits`、`parity`、`flow_control`）不区分大小写，但写错会直接报错，不会悄悄换成默认值。
- **先查手册再发指令**：用 `kb_search` / `kb_get` 查语法。`also_in_count > 0` 说明不同手册里有不同版本，照语法发送前应先看 `kb_get` 的 `also_in`。

> MCP 服务只监听本机回环地址，没有鉴权，本机任何进程都能调用。并强制校验 Origin：所有携带 `Origin` 头的请求（即浏览器环境，包括 DNS rebinding）一律返回 403，只有不带 Origin 的原生 MCP 客户端（Claude Code / Codex / Cursor / VS Code 等）可以接入——浏览器内 MCP 客户端不是受支持的入口。不需要时可以在设置里关闭（重启后生效）。
>
> 并发过载时：普通 HTTP 入口限制 32 并发，满时返回 `429`（带 `Retry-After: 1`）。`list_ports`、`get_status`、`get_sequence_status`、`disconnect`、`sequence_stop` 另有 4 个保留 HTTP 槽位，普通长调用占满入口后，新版无状态请求和已有旧版 session 的恢复请求仍可接入；保留槽位也满时同样返回 `429`。保留入口会核对正文中的方法与工具名，不信任单独的请求头，仍执行完整的 Origin、Host 与协议元数据校验；正文限长 4 MiB（超限 `413`），读取限时 1 秒（超时 `408`）。这些恢复工具同时使用独立的工具执行配额。
>
> 工具执行层满时，返回 `isError=true` 的「服务忙」结果，消息明确说明「本次调用未执行」，这种拒绝可以重试。**不能仅凭 `isError=true` 判断没有设备副作用或可以重发**：业务失败和取消同样会标记错误；已经发送的串口命令、部分写出的文件不可盲目重发，应检查 `sent`、`cancelled`、`retryable` 和错误说明，必要时续读或人工确认设备状态。

## 配置与数据

共享数据默认位于 `%APPDATA%\neoserial-shared`。GPUI 的私有配置和缓存分别位于 `%LOCALAPPDATA%\neoserial-gpui` 和其 cache 子目录。GPUI 可用 `NEOSERIAL_GPUI_DATA` 指定私有目录，或用程序旁的 `neoserial-gpui.portable` 标记启用 `data-gpui`。下列经典版目录说明适用于 Tauri。

经典版的**配置目录**（默认 `%APPDATA%\neoserial`）放设置和用户内容，**缓存目录**（默认 `%LOCALAPPDATA%\neoserial`）放可重建或体积大的文件。缓存目录不随漫游配置同步。两个目录可以在设置 → 通用 → 数据目录里查看并直接打开。

| 文件 | 位置 | 内容 |
|------|------|------|
| `settings.json` | 配置目录 | 串口默认值、界面偏好、主题、错误关键词、预设波特率、MCP、指令联想、更新检查等 |
| `sequence.json` | 共享目录 | 快捷指令模块、数据处理工具的配置与模板 |
| `send-history.json` | 共享目录 | 输入框发送历史（默认留 200 条，可调 50–1000） |
| `preferences.json` | 共享目录 | 串口默认值、波特率、错误关键词、联想偏好、知识库地址及 DPAPI 密文 |
| `kb-credential.dat` | 独立配置或迁移备份 | 旧格式加密凭据 |
| `command-index.json` | 缓存目录 | 手册指令缓存，可以重新刷新得到 |
| `logs\` | 缓存目录 | 默认的日志存盘位置 |
| `diagnostics\` | 缓存目录 | GPUI 版保留崩溃记录，Tauri 版保留前端诊断日志。与串口日志存盘相互独立 |
| `mcp-registry.json` | GPUI 数据目录，Tauri 固定为 `%APPDATA%\neoserial` | MCP 端口与已连端口，供 agent 发现实例 |

- **便携模式**：在 exe 同目录放一个空文件 `neoserial.portable`，配置和缓存都会存到 `<exe 目录>\data`，WebView2 数据也一样。也可以用环境变量 `NEOSERIAL_DATA_DIR` 指定目录，它的优先级更高。两种方式都只在启动时生效，已有数据不会自动搬过去。
- **Tauri 的 registry 不随便携目录移动**：它是 agent 找实例的约定位置。条目带心跳，读取方会检查是否新鲜，即使被漫游同步到别的机器也不会误导 agent。
- 配置文件损坏时会改名为 `.bad` 备份，然后使用默认值；文件先写到临时文件再改名，断电不会留下写了一半的 JSON。
- 多个窗口和 agent 同时修改设置时，只提交改动的字段，互不覆盖。

## 开发

### 环境

- Windows 10/11 x64，已安装 WebView2
- [Rust](https://rustup.rs/) stable（MSVC 工具链）与 Tauri 2 的 [系统依赖](https://v2.tauri.app/start/prerequisites/)
- Node.js：构建前端用 20 及以上即可；`npm run test:unit` 依赖 Node 原生的 TypeScript 类型剥离，需要 **22.18 或更高**
- 浏览器回归测试需要本机装有 Chrome 或 Edge

### 构建

```bash
npm install
npm run tauri dev                       # 开发模式（Vite + Cargo，前端改动热重载）
npm run tauri build                     # 发布构建：NSIS 安装包 + 更新包签名
npm run tauri build -- --no-bundle      # 只编译 exe，不打包
```

`tauri.conf.json` 开了 updater 产物签名，打安装包时需要设置 `TAURI_SIGNING_PRIVATE_KEY`（以及 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`），否则打包这一步会报错。本地自用可以加 `--no-bundle`，产物在 `src-tauri/target/release/neoserial.exe`，可以直接运行。

代码里保留了非 Windows 平台的 `serialport` 兜底路径，但目前只发布和测试 Windows 版。

### 编译期注入默认知识库（可选）

构建时设置下面两个环境变量，它们会编译进二进制作为兜底值：内网用户装上就能用指令联想，不用自己填地址和 Key。用户在设置页填了值的话，以用户填的为准。

```bash
NEOSERIAL_KB_BASE_URL=http://kb.intranet:8200
NEOSERIAL_KB_API_KEY=kb_xxxxxxxx
```

- 注入值不会写进配置文件，也不会下发给界面：设置页只显示"已内置（留空即用）"，`get_settings` 和 devtools 里都拿不到。清空输入框就回到内置值。
- 不设置就等于没配置，联想只用发送历史。CI 从 GitHub Secrets 读取同名变量。本地可以写在 `src-tauri/.cargo/config.toml` 的 `[env]` 段（已 gitignore）：
  ```toml
  [env]
  NEOSERIAL_KB_BASE_URL = "http://kb.intranet:8200"
  NEOSERIAL_KB_API_KEY = "kb_xxxxxxxx"
  ```
  注意 TOML 里要加引号，GitHub Secret 输入框和 shell export 里**不要加引号**。万一带上了引号，`clean_injected` 也会把外层引号去掉。
- 改了变量要重新编译才生效（`build.rs` 声明了 `rerun-if-env-changed`）。
- **注入的 Key 会随二进制一起分发，用 `strings` 就能看到。** Secrets 只能保证 Key 不进 git 历史，不能保证安装包里没有 Key。所以这种方式只适合内网只读接口；要彻底解决，得让客户端不持有长期 Key。

### 测试

```bash
cd src-tauri && cargo test     # Rust 单元测试
npm run test:unit              # 前端纯函数与源码契约测试（node --test，Node ≥ 22.18）
npm run check                  # svelte-check 类型检查
npm run test:connection        # 连接回归：端口选择、自动重连勾选交互
npm run test:settings          # 设置回归：损坏恢复、复用、快捷键、持久化
npm run test:panels            # 面板显隐回归：主界面功能区按设置显隐
npm run test:ui                # 界面回归：快捷指令表、发送区开关、窗口布局
npm run test:persistence       # 持久化回归：面板自动保存、设置并发保存
npm run test:logs              # 日志回归：跟随/暂停、诊断导出、HEX 布局、复制、留存和性能
npm run test:frontend-diagnostics # 前端诊断：未知控件/命令/事件、状态、脱敏、限流、导出及界面记录
npm run test:notifications     # 失败提示：去重、复制详情、各操作错误与窗口隔离
npm run test:activity          # MCP 活动：生命周期、端口隔离、快照竞态与日志导航
```

- 上述前端浏览器回归不需要 Rust 和串口设备：它们会启动临时 Vite 服务和独立的无头 Chrome/Edge，使用模拟 IPC，不读写真实配置。找不到浏览器时，用 `BROWSER_BINARY` 指定可执行文件路径。
- `npm run test:ui -- --screenshots <目录>` 会额外输出浅色、深色和最小窗口尺寸的截图（数据为模拟）。
- `tests/browser/` 下还有按功能拆分的回归脚本：
  - 用同一套无头环境、可以直接 `node tests/browser/<名称>.mjs` 运行的：`auto-connect-selection`、`auto-reconnect-notifications`、`com-selection`、`flight-recorder`、`frontend-diagnostics`、`log-diagnostics`、`log-follow-settings`、`log-hex-layout`、`log-regressions`、`mcp-activity`、`mcp-setup`、`motion-regressions`、`notifications`、`panel-visibility`、`persistence-regressions`、`replay-backpressure`、`settings-groups`、`settings-help`、`settings-recovery`、`settings-reuse`、`settings-scrollbar`、`settings-shortcuts`、`titlebar-layout`、`ui-failure-diagnostics`、`ui-regressions`、`update-reminder`。
  - 其余脚本（`codec-*`、`log-settings`、`mcp-settings`、`port-tip`、`settings-close`、`theme-window`）需要先手动起 Vite 和远程调试浏览器，或者需要一个**一次性**的原生实例（单独的 `NEOSERIAL_DATA_DIR` 并开启 WebView2 远程调试）。`log-copy`、`log-retention`、`log-performance` 不单独跑，由 `log-regressions` 在无头环境里调用。运行方式见各脚本头部注释，不要对着自己日常用的配置跑。

### 发布

1. 同步修改版本号：`package.json`、`src-tauri/Cargo.toml`、`src-tauri/tauri.conf.json`，以及 `src/components/SettingsDialog.svelte`、`src/components/UpdaterCard.svelte` 里的版本兜底文案；`package-lock.json` 和 `Cargo.lock` 会随之更新，一并提交。
2. 更新 `.github/workflows/release.yml` 里的 `releaseBody`（本次更新说明）。
3. 推送 `v*` tag。CI 会构建并签名 NSIS 安装包、生成 `latest.json`、上传免安装版，然后把安装包和改写过下载地址的 `latest.json` 同步到镜像服务器。

需要配置的 Secrets：

| Secret | 用途 |
|--------|------|
| `TAURI_SIGNING_PRIVATE_KEY` / `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | 更新包签名（必需） |
| `NEOSERIAL_KB_BASE_URL` / `NEOSERIAL_KB_API_KEY` | 编译期注入默认知识库（可选，不配就不注入） |
| `SERVER_SSH_KEY_B64` / `MIRROR_HOST` / `MIRROR_USER` / `MIRROR_PATH` | 同步到更新镜像（可选，这一步失败不影响发布） |

### 技术栈与架构

前端 Svelte 5 + TypeScript + Tailwind CSS + Vite；后端 Rust + Tauri 2 + windows-sys（overlapped I/O）+ crossbeam-channel + rmcp（MCP）。线程模型、数据通路、多窗口事件路由、MCP 内部实现和目录结构见 [ARCHITECTURE.md](ARCHITECTURE.md)。

## 已知限制

- 只提供 Windows x64 版本。
- 时间戳固定按 UTC+8 显示（`src-tauri/src/util/time_fmt.rs`）。
- MCP 服务没有鉴权（见上文）。

## 许可证

[MIT](LICENSE)
