# Win16 与 DOS 原生启动测试

使用 Windows 原生架构的 PowerShell 7。默认测试仓库 `dist/x64` 或 `dist/arm64` 中的一整套 MSVC 构建。第一次只下载并验证选定的样本，后续默认使用本地缓存。

```powershell
.\scripts\build.ps1 -Architecture x64 -Offline -NonInteractive
.\scripts\test-guests.ps1 -Fetch -VerifyOnly
.\scripts\test-guests.ps1 -Engine both -RequireReady
.\scripts\test-guests.ps1 -Launcher gui -Engine both -RequireReady
```

离线构建要求本机已有 Rust 依赖。在 ARM64 机器上将构建架构替换为 `arm64`。可用 `-RuntimeDirectory` 指定其他本机构建目录。只需部分样本时，下载和测试都加相同的 `-Name` 选择。

[样本清单](catalog.json)固定来源、压缩包和所取成员的字节数及 SHA-256。缓存位于 `.dev/guests`。来源包括 [Win16 软件归档](https://win16.page/_free1.htm)、[PFE](https://www.lancaster.ac.uk/~steveb/cpaap/pfe/pfefiles.htm)、[FreeDOS 游戏](https://www.ibiblio.org/pub/micro/pc-stuff/freedos/files/repositories/latest/games/)、[压缩工具](https://www.ibiblio.org/pub/micro/pc-stuff/freedos/files/repositories/latest/archiver/) 和 [开发工具](https://www.ibiblio.org/pub/micro/pc-stuff/freedos/files/repositories/latest/devel/)。样本按各自许可使用，仓库不分发二进制文件。上游更新后若摘要不符，先核对来源和版本。

`backgam`、`cbrk`、`connect4` 和 `life` 的 ZIP 使用 Implode 压缩。需在 PATH 或标准安装目录中有可信的 `7z.exe`，也可在下载和运行时传入 `-SevenZip 'C:\工具\7z.exe'`。只读取指定成员的标准输出。Windows 直接启动的是本机启动器，旧程序只交给 Compat16 加载。

## 如何判定启动

每项测试在独立的 Windows 私有桌面中运行。测试脚本不会切换到该桌面。启动器使用临时 AppContainer 身份和 Windows 作业对象。作业限制 8 个进程及 1 GiB 内存。每项默认限时 65 秒、3,500 万条指令，监测日志总量并在超过 8 MiB 后终止。工作目录、用户配置和日志按样本与引擎隔离。`--local-dos-drive` 控制 DOS 路径映射，进程访问权限另由 Windows 控制。

- Win16 要求 InitTask 完成，进入 GetMessage 或已观察到的 PeekMessage 与 WaitMessage 循环。同一稳定、可见、可用的主窗口须两次响应 WM_NULL，且各自的探测区间内能核对对应来宾窗口过程的进入和返回。仅收到原生窗口响应不足以通过。
- DOS 控制台测试显式指定 `--dos-window`，图形入口检测其默认行为。仅在成功绘制非空文本或非单色图像、模式和尺寸符合清单、恰好一个显示窗口且响应两次探测后通过。尺寸为来宾字符网格或像素数。
- `-RequireReady` 使任何未通过的样本导致脚本失败。探测成功后测试框架主动停止作业，此时 `stop=window-responsive` 和 `exit=125` 表示受控停止。判断请看 `status`、`cleaned`、`probes` 和来宾证据。程序提前退出、预算耗尽和原生弹窗均不能代替就绪证据。

## x64 本地回归记录

同一组发布构建，每个样本各用控制台与图形入口启动，分别选择 JIT 和解释器。两种入口各 26 项全部通过，全部作业已回收。结果只覆盖启动和窗口响应，未验收完整游戏流程、实际程序的键鼠操作、文件保存、声音、逐像素图像或 ARM64 硬件。

| 清单 ID | 两种引擎和两个入口观察到的行为 |
| --- | --- |
| `3dlife10` | PeekMessage 与 WaitMessage 循环，来宾回调返回 |
| `backgam`、`cbrk`、`checkers`、`connect4`、`amaze232`、`life`、`pfe101` | GetMessage 循环，来宾回调返回 |
| `row4`、`vitetris` | 文本 80×25 |
| `sudoku86`、`blkdrop` | VGA 320×200 |
| `ewsnake` 单文件 | VGA 640×480 |

**EWSnake 使用[内置 DPMI](../dpmi.md)。** 旧版在缺少 DPMI 时曾以 110 退出。现在清单只提取游戏本身。测试要求观察到 INT 31h 内存分配和实模式中断模拟，检查已记录的返回状态，并拒绝出现 INT 21h/4Bh 外部启动请求。游戏还必须绘制画面并通过窗口响应检查。

```powershell
.\scripts\test-guests.ps1 -Name ewsnake -Engine both -RequireReady
```

## 控制台输出与 DPMI

[工具清单](dpmi.json)使用相同的下载、散列、私有桌面和作业限制。测试在临时目录中生成[固定的压缩文件和 Lua 脚本](../../scripts/win16-startup/dpmi-input.psm1)，检查程序退出码为 0，且标准输出恰好为 18 字节的 `COMPAT16-DPMI-4950`，无尾随换行。Bzip2、Lzip、Unzip 和 Lua 还要通过内置 DPMI 检查。GZIP386 是普通 DOS 对照，要求记录到正常的 DOS 退出且没有 INT 31h 调用。Lzip 启动时需先解包，工具组默认上限为 6,500 万条指令、120 秒。可以显式降低上限以诊断启动阶段。

```powershell
.\scripts\test-guests.ps1 -DpmiTools -Fetch -VerifyOnly
.\scripts\test-guests.ps1 -DpmiTools -Engine both -RequireReady
```

## 单窗口切换与关闭

[合成程序](../../scripts/win16-startup/DosWindowFixture.cs)在私有桌面上运行，不使用下载样本。测试仅操作本次作业中的合成显示窗口。窗口缩放到 711×433 后，两个定向发送的空格字符驱动程序从文本切换到 320×200 VGA，再返回文本。逐步检查同一窗口、缩放尺寸、绘制和响应。最后分别在 BIOS 等待按键和轮询按键时关闭该窗口，要求宿主自行正常退出并返回 0。这 8 项检查独立于上表的启动检查。

```powershell
.\scripts\test-guests.ps1 -WindowFixture -Engine both
.\scripts\test-guests.ps1 -WindowFixture -Engine both -Launcher gui
```

## 故障定位

- LIFE 的无文件内容段最小长度为 1 字节，启动时读取该段首个字。Compat16 的 Windows NE 装载器为此类非自动数据段按 16 字节分配零填充空间。入口和重定位合法性仍按原始边界检查。[NE 回归](../../crates/formats/tests/ne_loader.rs)枚举了 1 到 65,536 字节的分配计划，并在段边界检查实际清零和越界拒绝。
- EWSnake 启动配套程序需要空命令尾的 DOS EXEC、受支持的 TSR 驻留路径，以及置位 CR0.PE 后首次远跳转的正确特权检查。见 [DOS 子进程回归](../../crates/runtime/src/win16_dos_exec_fcb_tests.rs) 和 [CPU 回归](../../crates/cpu/src/tests/jit/acceleration.rs)。TSR 限于可安全保留本进程分配的路径，未开放所有驻留方式。
- 保护模式切换的回归在两个引擎下分别遍历全部 65,536 个实模式 CS、DS、SS 值，每次执行 LGDT、写 CR0、远跳转、出栈、读数据。三个段值按固定关系配对，未穷举三者的笛卡尔积。单独检查新的目标选择子低两位为 1、2、3 时，跳转至指定的 0 级非一致代码段仍触发 #GP。

每次运行生成 `target/verification/guests/<编号>/results.json`、宿主构建摘要 `runtime.json` 和分项日志。运行后清除本次复制的四个宿主文件。使用 `-TraceInstructions` 或 `-WatchMemory 0x1072A:14` 记录指令或写入历史，这会改变多指令 JIT 路径。Win16 默认保留启动记录与近期回调，`-CompleteWin16Trace` 会记录更多高频调用，轮询程序可能触发输出上限。
