<p align="center">
  <img src="assets/icon.svg" width="112" height="112" alt="">
</p>

<h1 align="center">Compat16</h1>

<p align="center">
  DOS and Win16 compatibility for modern Windows<br>
  Windows AMD64 · Windows ARM64 · Rust 2024
</p>

<p align="center">
  <a href="#english">English</a> ·
  <a href="#简体中文">简体中文</a> ·
  <a href="#build-and-run">Build from source</a> ·
  <a href="https://github.com/JamesLinYJ/Compat16/actions/workflows/windows.yml">Windows CI</a> ·
  <a href="LICENSE">LGPL-2.1-or-later</a>
</p>

## English

Compat16 runs 16-bit DOS (COM/MZ) and early Win16 (NE) programs inside native Windows processes.
Its x86 engine executes guest instructions, while the compatibility layer maps files, windows and input
to Windows services and manages guest memory, handles and calling conventions.

**Start with the launcher.** Build for the Windows machine that will run Compat16,
not for the old program. You can launch a program directly without installing system integration.
Bring your own application and companion files.

### Build and run

From the repository root in Windows PowerShell, prepare the build environment:

```powershell
.\scripts\configure.ps1
```

[Configuration](scripts/configure.ps1) prepares [Rust 1.99.0](rust-toolchain.toml) under `.dev`.
It checks for Visual Studio 2022 or newer with **both** x86/x64 and ARM64 C++ tools,
plus Windows SDK libraries for both targets. Installing missing shared build tools is a separate,
machine-wide change that requires administrator approval.

Choose **one** row, or run `.\scripts\build.ps1` for the interactive menu.

| Windows host | PowerShell build command | Open after building |
| --- | --- | --- |
| AMD64 (x64) | `.\scripts\build.ps1 -Architecture x64 -NonInteractive` | `dist\x64\compat16w.exe` |
| ARM64 | `.\scripts\build.ps1 -Architecture arm64 -NonInteractive` | `dist\arm64\compat16w.exe` |

For example, on x64, check the available options or launch a program you supply:

```powershell
.\dist\x64\compat16.exe --help
.\dist\x64\compat16.exe 'D:\LegacyApps\APP.EXE'
```

On ARM64, use `dist\arm64` instead. Keep the complete output directory, including
`manifest.json` and the license notices. The four runtime files work together:

| File | Purpose |
| --- | --- |
| `compat16.exe` | Console launcher |
| `compat16w.exe` | GUI launcher |
| `compat16.dll` | Runtime and compatibility services |
| `compat16host.exe` | Isolated native API helper |

### What the Windows checks establish

[The baseline run at `037e4d3`](https://github.com/JamesLinYJ/Compat16/actions/runs/42796169675)
passed on both native runners (`windows-2022` x64 and `windows-11-arm` ARM64).
The [workflow](.github/workflows/windows.yml) built and staged both packages and exercised
selected COM/NE, DLL, heap and dialog behavior. Its startup diagnostics use controlled fixtures,
not a complete third-party application.

**Compatibility is still in development.** A successful build, launch or test suite does not certify
a particular application. Check the operations you need, such as opening a file, using a dialog and
saving the result. Graphics layout, some system interfaces and interprocess workflows remain incomplete.
Windows 10 22H2 is a target baseline, not a result from those two runners.

### Launcher and guest options

Open `compat16w.exe` without arguments for the native Windows launcher. Choose or drop a program, supply optional arguments and a working directory, then select **运行** (Run). The built-in log pane streams runtime messages and exit status; it keeps recent output while the complete log remains on disk. Recent programs and advanced settings are saved under `%LOCALAPPDATA%\Compat16`. The window remains available after a launch or error, and closing it leaves launched programs running. `compat16.exe` also opens this window without arguments; it retains its console behavior when arguments are supplied.

Installed legacy-image launches, explicit program paths and internal child launches go directly to the engine. The launcher window is written in Rust using Win32 controls and starts each application in a separate runtime process. Its DPI and control theme apply only to that UI process.

For scripts, `--command-tail TEXT` preserves quotes and spacing in the guest argument text. Use it before `PROGRAM`, without additional positional arguments. `--working-directory PATH` selects the initial directory; the default remains the program's folder. Win16 command text uses the selected Windows ANSI encoding, while DOS command text uses the DOS code page.

`--code-page 437` selects the built-in US/437 DOS country profile; `--code-page 936` selects PRC/936. Their country records, collation and uppercase tables do not depend on the host locale. CP936 filenames preserve double-byte character boundaries. Other country/code-page pairs and runtime country changes remain unsupported.

`--dos-version 7.00` selects the initial program's reported DOS compatibility version (default 5.00). INT 21h/AH=30h reads the live version word at PSP:40h, including later guest changes. This does not change the true 5.50 identity from AX=3306h or add another DOS release's internal services; child programs start with their normal default version.

Win3.1 SHELL registry queries present `REG_EXPAND_SZ` default values as their original text, preserving environment references such as `%SystemRoot%`. This string view reads the Windows key without changing its stored type or value. KERNEL's Win32 registry thunks retain native query behavior.

### Optional profile guided optimization

PGO uses the pinned Rust 1.99.0 profiler runtime, its bundled COFF linker, and the `llvm-tools-preview` component. Install that optional component into the same Rust installation used by the build script. For the project-local toolchain:

```powershell
$previousRustupHome = $env:RUSTUP_HOME
try {
    $env:RUSTUP_HOME = Join-Path $PWD '.dev\rustup'
    .\.dev\cargo\bin\rustup.exe component add llvm-tools-preview --toolchain 1.99.0
} finally { $env:RUSTUP_HOME = $previousRustupHome }
```

Generate, collect real workloads, merge, and rebuild with the profile:

```powershell
.\scripts\build.ps1 -Architecture amd64 -Pgo generate -NonInteractive
.\scripts\pgo.ps1 -Action Collect -Architecture amd64 -Workload app-console -GuestPath 'D:\LegacyApps\APP.EXE'
.\scripts\pgo.ps1 -Action Collect -Architecture amd64 -Launcher windowed -Workload app-gui -GuestPath 'D:\LegacyApps\GUI.EXE'
.\scripts\pgo.ps1 -Action Merge -Architecture amd64
.\scripts\build.ps1 -Architecture amd64 -Pgo use -NonInteractive
```

Use `arm64` for ARM64; collect each architecture separately on Windows that can run it. `Collect` accepts `-GuestArguments`, `-RuntimeArguments`, and `-ExpectedExitCode` and waits for normal application exit. Descendant helpers inherit profiling settings. All four files are instrumented together; collection requires executed functions in the selected launcher and engine DLL, while merging reports unexercised launchers or helper code. Use representative DOS and Win16 operations, including native helper workflows, before comparing performance. Forced termination may lose data. The [LLVM Windows profile writer](https://github.com/llvm/llvm-project/blob/main/compiler-rt/lib/profile/InstrProfilingUtil.c) uses ANSI file paths, so collection requires a checkout path representable in the system code page.

Instrumented builds and profiles stay under `target/pgo`; `dist` receives only regular or profile-optimized releases. New generation preserves earlier sessions and selects a fresh one. Profiles from changed source, Rust/LLVM tools, build settings, architecture, or modified profile files are rejected. Missing function warnings remain visible during the profile-use build. PGO availability and speedup require native collection and measurement; flags alone do not establish either. See the [Rust PGO guide](https://doc.rust-lang.org/rustc/profile-guided-optimization.html) and [LLVM profile tool](https://llvm.org/docs/CommandGuide/llvm-profdata.html).

The profiler and LLVM tools are development requirements. Profile-use releases contain no collection instrumentation and keep the regular build's Windows target and CPU baseline; no `target-cpu=native` tuning is added. The runtime compatibility baseline is Windows 10 22H2; actual acceptance on that system is checked separately from compilation.

### Install and uninstall

System integration is optional. If you only need the launcher, skip this step.
The [installer](scripts/install.ps1) checks the local `dist` manifest for the native architecture.
After building, install from **administrator PowerShell**:

```powershell
.\scripts\install.ps1
```

To remove that integration later, run the [uninstaller](scripts/uninstall.ps1) from **administrator PowerShell**:

```powershell
.\scripts\uninstall.ps1
```

Installation copies the native runtime and adds its own Windows legacy application launch entry. Uninstallation removes unchanged files and settings recorded by this installation, retaining other software's settings and additional files.

The COM shell open command dispatches files by their image format: DOS COM/MZ and Win16 programs enter Compat16, while native PE files named `.com` run through Windows. The previous COM command is recorded and restored during uninstall if it still belongs to this installation. Global `.exe` associations stay unchanged.

The ARM64 package includes `system/ntvdm64.dll`, a system launch component built with the runtime. The installer adds it only when the system module is absent and records its hash for removal. Its filename and export follow the Windows launch interface; it is part of Compat16.

Double-click launching requires a Windows legacy-image callback. Microsoft documents the `NtVdm64` mechanism's absence on Windows 10 ARM; availability and behavior on later ARM64 versions require native validation. Explicit launcher invocation does not require system integration. [Microsoft documentation](https://learn.microsoft.com/en-us/windows/win32/winprog64/application-installation)

### Development

The architecture separates guest CPU execution, DOS / Win16 ABI translation, and native Windows calls. See [AGENTS.md](AGENTS.md) for concise guidance applicable to all contributors and development tools.

Windows ARM64 and AMD64 builds use an independent, bounded Cranelift JIT for hot
integer blocks, directly linked integer regions and budgeted checked RAM loops,
with a per-user persistent compilation cache. Normal x87 add/subtract/multiply/divide use generated integer code with
80-bit results and x87 rounding semantics. Bounded floating blocks keep register
state in SSA across arithmetic, stack operations and certified raw 80-bit RAM
loads/stores. The CPU owns checked memory operands and exception
delivery; generated code computes only owned values and flags. Other instructions
retain checked interpreter execution.
Use `--cpu-engine interpreter` to disable JIT, `--no-jit-cache` to disable disk
persistence, and `--jit-stats` to inspect the
active CPU's counters. See [the JIT execution contract](crates/jit/README.md)
for supported instructions, cache ownership and validation limits.

GDI.308 (`GetOutlineTextMetrics`) supports the fixed mapping modes MM_TEXT, MM_LOMETRIC, MM_HIMETRIC, MM_LOENGLISH, MM_HIENGLISH, and MM_TWIPS through a bounded modern Unicode GDI query. MM_ISOTROPIC and MM_ANISOTROPIC stay rejected. The 114-byte Win16 layout, relative 16-bit name offsets, partial-prefix copies, low-byte name projection, query size, and rounded stored size were checked against the Windows 3.1 SDK header and static debug-binary evidence ([SDK disk image](https://diskettes.pcjs.org/pcx86/sdk/windows/3.10/WIN31SDK-DISK02.json)). This is limited compatibility evidence, not a clean-room claim or proof of equivalence across fonts, locales, drivers, or mapping modes. Modern per-field checked narrowing, a bounded native allocation, and transactional output are deliberate safety adaptations: unsupported mapping modes, unrepresentable fields/sizes, malformed names, and invalid declared guest buffer capacities are rejected without output. Original debug buffer poisoning, 16-bit overflow, and divide faults are not reproduced. No original binary was executed for this comparison. Existing third-party notices remain applicable.

Release builds remap source paths and package only runtime files, required notices, and file checksums. Local toolchains and build caches are excluded from the repository and release package.

The workspace is licensed under [LGPL-2.1-or-later](LICENSE).
See the [third-party notices](LICENSES/NOTICE.txt), [Microsoft MS-DOS terms](LICENSES/Microsoft-MS-DOS-MIT.txt),
[dependency notices](LICENSES/DEPENDENCIES.txt) and [JIT dependency notices](LICENSES/JIT-DEPENDENCIES.txt).
The [Win16 ABI catalog](abi/README.md) documents interface provenance and authoring rules.

---

## 简体中文

Compat16 在现代 Windows 的原生进程中运行 DOS（COM/MZ）和早期 Win16（NE）程序。
x86 引擎执行旧程序的指令，兼容层负责管理客体内存、句柄和调用约定，并把文件、窗口和输入操作映射到 Windows 服务。

**首次使用建议直接打开启动器。** 请按运行 Compat16 的 Windows 电脑选择架构，而不是按旧程序的位数选择。
直接启动无需安装系统集成，旧程序及其配套文件由你提供。

### 快速开始

在 Windows PowerShell 中进入仓库根目录，先准备构建环境：

```powershell
.\scripts\configure.ps1
```

[配置脚本](scripts/configure.ps1)会在 `.dev` 下准备 [Rust 1.99.0](rust-toolchain.toml)。
它会同时检查 Visual Studio 2022 或更高版本的 x86/x64 和 ARM64 C++ 工具，以及两种架构的 Windows SDK 库。
补装缺少的共享构建工具会影响整台机器，需要管理员权限。

下表**任选一行**，也可以直接运行 `.\scripts\build.ps1` 打开架构选择菜单。

| Windows 主机 | PowerShell 构建命令 | 构建后打开 |
| --- | --- | --- |
| AMD64（x64） | `.\scripts\build.ps1 -Architecture x64 -NonInteractive` | `dist\x64\compat16w.exe` |
| ARM64 | `.\scripts\build.ps1 -Architecture arm64 -NonInteractive` | `dist\arm64\compat16w.exe` |

以 x64 为例，第一条命令查看选项，第二条把示例路径换成你自己的程序：

```powershell
.\dist\x64\compat16.exe --help
.\dist\x64\compat16.exe 'D:\LegacyApps\APP.EXE'
```

ARM64 请改用 `dist\arm64`。保留完整的输出目录，包括 `manifest.json` 和许可声明。
其中四个运行时文件需要放在一起：

| 文件 | 用途 |
| --- | --- |
| `compat16.exe` | 控制台启动器 |
| `compat16w.exe` | 图形启动器 |
| `compat16.dll` | 运行时与兼容层 |
| `compat16host.exe` | 隔离原生服务调用的辅助进程 |

### Windows 测试验证了什么？

[基线提交 `037e4d3` 的 CI 记录](https://github.com/JamesLinYJ/Compat16/actions/runs/42796169675)显示，
x64（`windows-2022`）和 ARM64（`windows-11-arm`）两个原生环境均通过了[工作流](.github/workflows/windows.yml)。
检查包括构建、整理运行包，以及部分 COM/NE、DLL、堆和对话框行为。启动诊断环节用的是受控测试样例，并未验证完整的第三方应用。

**兼容性仍在开发中。** 编译成功、打开窗口或测试通过，都不能保证某个应用能正常完成工作。
请实际检查打开文件、操作对话框、保存结果等关键步骤。图形布局、部分系统接口和跨程序交互仍需完善。
Windows 10 22H2 是兼容性目标，不是上述两个环境的实测结论。

### 启动器与程序选项

不带参数打开 `compat16w.exe` 会显示原生 Windows 启动窗口。选择或拖入程序，填写可选的参数、工作目录，再点击“运行”。内嵌日志窗格实时显示运行消息和退出状态，保留最近输出，完整日志仍存储在文件中。最近使用的程序和高级设置保存在 `%LOCALAPPDATA%\Compat16`。程序启动或出错后，窗口保持打开；关闭窗口不会结束已经启动的程序。`compat16.exe` 无参数时也显示此窗口，带参数时保留控制台行为。

安装系统接管后双击旧程序、显式传入程序路径以及内部子进程启动，均直接进入执行引擎。界面用 Rust 调用 Win32 原生控件实现，每个旧程序在独立运行时进程中执行；界面的 DPI 和控件主题只应用于界面自身。

脚本可以在 `PROGRAM` 前使用 `--command-tail TEXT` 保留旧程序参数中的引号和空格，此时不能再附加位置参数。`--working-directory PATH` 指定初始工作目录，默认仍为程序所在文件夹。Win16 命令文本使用所选的 Windows ANSI 编码，DOS 命令文本使用 DOS 代码页。

`--code-page 437` 使用内置的美国/437 DOS 国家配置，`--code-page 936` 使用中国/936 配置。国家信息、排序表和大小写表不依赖宿主区域设置，CP936 文件名转换保留双字节字符边界。其他国家与代码页组合及运行时国家切换仍未实现。

`--dos-version 7.00` 选择初始程序看到的 DOS 兼容版本，默认仍为 5.00。INT 21h/AH=30h 读取 PSP:40h 的实时版本字，也反映客体随后写入的值。此选项不改变 AX=3306h 的真实 5.50 标识，也不会增加其他 DOS 版本的内部服务；子程序从其正常默认版本开始。

Win3.1 SHELL 注册表查询将 `REG_EXPAND_SZ` 默认值按原文字符串呈现，保留 `%SystemRoot%` 等环境引用。此视图读取 Windows 原键，不改变存储的类型和值。KERNEL 的 Win32 注册表接口保留原生查询行为。

### 可选的 PGO 优化

PGO 使用固定的 Rust 1.99.0，需要对应 Windows 架构的分析运行库及同一工具链中的 `llvm-tools-preview`；项目本地工具链的安装命令和完整流程见上方 [PGO 说明](#optional-profile-guided-optimization)。使用 `build.ps1 -Pgo generate` 生成四个插桩文件，再通过 `pgo.ps1 -Action Collect` 运行实际 DOS / Win16 工作负载，正常退出后执行 `-Action Merge`，最后使用 `build.ps1 -Pgo use` 构建。

ARM64 与 AMD64 的数据分别收集。脚本检查源码、编译设置、工具链、架构及文件校验值，拒绝过期或不兼容的数据；辅助进程继承收集设置，未实际执行的入口会明确提示。插桩文件和数据位于 `target/pgo`，普通或优化发行包位于 `dist`。原生收集是否成功、程序是否正常运行及性能是否改善仍需实际测量。

分析工具只用于开发阶段。最终优化包保留普通构建的 Windows 目标和 CPU 基线，运行时兼容基线为 Windows 10 22H2；目标系统上的运行确认与编译检查分别进行。LLVM 的 Windows 分析写入器使用 ANSI 路径，收集所用的仓库路径需能由系统代码页表示。

### 安装与还原

系统集成是可选项。只用启动器时可以跳过。[安装脚本](scripts/install.ps1)会检查本地 `dist` 目录中与主机架构匹配的清单。
编译完成后，在**管理员 PowerShell**中安装：

```powershell
.\scripts\install.ps1
```

安装脚本复制当前架构的运行时，并添加自己的 Windows 旧程序启动入口。卸载时只撤销安装记录中未被修改的文件和设置，保留其他软件的设置及额外文件。

COM 的 Shell 打开命令按文件格式分派：DOS COM/MZ 和 Win16 程序交给 Compat16，使用 `.com` 扩展名的原生 PE 程序仍交给 Windows 执行。旧的 COM 打开命令会记录在安装凭据中；卸载时若仍属于该安装，则恢复原值。全局 `.exe` 关联保持原样。

以后要移除系统集成时，再在**管理员 PowerShell**中运行[卸载脚本](scripts/uninstall.ps1)：

```powershell
.\scripts\uninstall.ps1
```

ARM64 包包含与运行时一起构建的系统启动组件 `system/ntvdm64.dll`。安装脚本仅在系统缺少该模块时添加它，并记录哈希以供卸载。文件名和导出名遵循 Windows 启动接口；该组件属于 Compat16。

双击启动需要 Windows 提供旧程序启动回调。微软记录 Windows 10 ARM 不包含 `NtVdm64` 机制；后续 ARM64 版本的接口可用性和行为需实机核验。直接调用启动器不依赖系统集成。[微软说明](https://learn.microsoft.com/zh-cn/windows/win32/winprog64/application-installation)

### 结构

```text
旧程序机器码 → x86 执行 → DOS / Win16 ABI → 参数与回调转换 → Windows API
```

| 目录 | 职责 |
| --- | --- |
| `crates/cpu` | CPU 状态、解码器适配与指令执行 |
| `crates/dos`、`crates/win16` | 客体接口与数据结构 |
| `crates/runtime` | 程序执行、内存及调用协调 |
| `crates/host` | Windows 服务与原生调用边界 |
| `crates/engine`、`crates/launcher` | 运行入口与动态库加载 |
| `scripts` | 配置、编译、安装与卸载 |

发布构建会映射源码路径，并只打包运行文件、必要许可文本和文件校验清单。编译缓存和本机开发环境不进入仓库或发行包。

### 参与开发

开发约定见 [AGENTS.md](AGENTS.md)。该文件面向所有贡献者和开发工具，不依赖特定编辑器或助手。

[Win16 ABI 目录](abi/README.md)记录了接口来源和维护规则。[JIT 说明](crates/jit/README.md)列出了已支持的指令、缓存和验证边界。可用 `--cpu-engine interpreter` 切换到解释器，或用 `--jit-stats` 查看计数。

项目采用 [LGPL-2.1-or-later](LICENSE)。沿用的数据、实现和依赖保留各自的许可与声明，详见[第三方说明](LICENSES/NOTICE.txt)、[微软 MS-DOS 条款](LICENSES/Microsoft-MS-DOS-MIT.txt)、[依赖声明](LICENSES/DEPENDENCIES.txt)及 [JIT 依赖声明](LICENSES/JIT-DEPENDENCIES.txt)。
