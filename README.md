<div align="center">

<img src="assets/icon.svg" width="112" height="112" alt="Compat16 icon">

# Compat16

**DOS and Win16 compatibility for modern Windows**

Windows ARM64 · Windows AMD64 · Rust 2024

[English](#english) · [简体中文](#简体中文)

</div>

---

## English

**Run DOS and Win16 applications on modern Windows.**

Compat16 runs legacy x86 programs on Windows AMD64 and ARM64.

**Compatibility is under development.** Some applications start but have problems with graphics, system calls, or communication between programs.

### Build and run

Run these commands in PowerShell from the repository root.

```powershell
.\scripts\configure.ps1
.\scripts\build.ps1
```

Configuration prepares the pinned Rust toolchain under `.dev` and checks Microsoft C++ Build Tools and the Windows SDK. Shared build tools are managed by Microsoft's installer. The build script offers an architecture menu; unattended builds can select a target directly:

```powershell
.\scripts\build.ps1 -Architecture arm64 -NonInteractive
.\scripts\build.ps1 -Architecture x64 -NonInteractive
```

Keep the four files in the same output directory, `dist/arm64` or `dist/x64`.

| File | Purpose |
| --- | --- |
| `compat16.exe` | Console launcher |
| `compat16w.exe` | GUI launcher |
| `compat16.dll` | Runtime and compatibility services |
| `compat16host.exe` | Isolated native API helper |

```powershell
.\dist\arm64\compat16.exe 'D:\LegacyApps\APP.EXE'
```

Supply the legacy application and its companion files yourself. Use the console launcher's `--help` option for available settings.

Open `compat16w.exe` and drop a program into the window. Choose its arguments and working directory, then select **Run**. Closing the launcher leaves running programs open. Recent programs, settings and logs are in `%LOCALAPPDATA%\Compat16`.

For DOS programs, the GUI launcher uses one resizable window for text and VGA output. The console launcher accepts `--dos-window` for the same display. Use `--local-dos-drive` to map the working directory as the DOS drive root. This option alone does not isolate a program from Windows. Compat16 provides [built-in DPMI](verification/dpmi.md) for 16-bit and 32-bit DOS clients, including DJGPP programs. EWSnake runs without `CWSDPMI.EXE`.

For scripts, use `--command-tail TEXT` before `PROGRAM` to preserve spacing and quotes. Omit additional positional arguments. Use `--working-directory PATH` to override the default program folder.

Choose `--code-page 437` for US English or `--code-page 936` for Simplified Chinese. Use `--dos-version 7.00` for a program that checks for DOS 7. The default reported version is 5.00.

For diagnostics, `--cpu-engine interpreter` disables JIT, `--no-jit-cache` disables disk caching, and `--jit-stats` shows counters.

### Verification

Run `.\scripts\verify.ps1` on Windows for the TLA+ models, Tear property tests, MSVC tests and startup diagnostics. See [verification](verification/README.md) for the prerequisites and the separate Kani, Lean and Anneal proofs. The [Win16 and DOS startup checks](verification/guests/README.md) use the native Windows launchers and require a separate opt-in download.

### Optional profile guided optimization

PGO uses the pinned Rust 1.100.1 profiler runtime, its bundled COFF linker, and the `llvm-tools-preview` component. Install that optional component into the same Rust installation used by the build script. For the project-local toolchain:

```powershell
$previousRustupHome = $env:RUSTUP_HOME
try {
    $env:RUSTUP_HOME = Join-Path $PWD '.dev\rustup'
    .\.dev\cargo\bin\rustup.exe component add llvm-tools-preview --toolchain 1.100.1
} finally { $env:RUSTUP_HOME = $previousRustupHome }
```

Collect a profile for each architecture using your own workloads.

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

After building, run from an **administrator PowerShell**:

```powershell
.\scripts\install.ps1
# Remove this installation's integration:
.\scripts\uninstall.ps1
```

Installation copies the native runtime and adds its own Windows legacy application launch entry. Uninstallation removes unchanged files and settings recorded by this installation, retaining other software's settings and additional files.

The COM shell open command dispatches files by their image format: DOS COM/MZ and Win16 programs enter Compat16, while native PE files named `.com` run through Windows. The previous COM command is recorded and restored during uninstall if it still belongs to this installation. Global `.exe` associations stay unchanged.

The ARM64 package includes `system/ntvdm64.dll`, a system launch component built with the runtime. The installer adds it only when the system module is absent and records its hash for removal. Its filename and export follow the Windows launch interface; it is part of Compat16.

Double-click launching requires a Windows legacy-image callback. Microsoft documents the `NtVdm64` mechanism's absence on Windows 10 ARM; availability and behavior on later ARM64 versions require native validation. Explicit launcher invocation does not require system integration. [Microsoft documentation](https://learn.microsoft.com/en-us/windows/win32/winprog64/application-installation)

See [LICENSE](LICENSE) for project terms. Adopted data, implementations, and dependencies retain their applicable notices.

---

## 简体中文

Compat16 可在 Windows AMD64 和 ARM64 上运行旧版 x86 DOS 和 Win16 程序。

**兼容性仍在完善。** 部分程序启动后可能遇到图形、系统调用或进程通信问题。

### 快速开始

在 Windows 的 PowerShell 中，从项目根目录运行以下命令。

```powershell
.\scripts\configure.ps1
.\scripts\build.ps1
```

配置脚本准备固定版本的 Rust，并检查 Microsoft C++ 构建工具与 Windows SDK。Rust 环境放在项目的 `.dev` 目录；系统构建工具由微软安装器管理。编译脚本提供架构选择，也可直接指定：

```powershell
.\scripts\build.ps1 -Architecture arm64 -NonInteractive
.\scripts\build.ps1 -Architecture x64 -NonInteractive
```

请将以下四个文件保存在同一输出目录 `dist/arm64` 或 `dist/x64`。

| 文件 | 用途 |
| --- | --- |
| `compat16.exe` | 控制台启动器 |
| `compat16w.exe` | 图形启动器 |
| `compat16.dll` | 运行时与兼容层 |
| `compat16host.exe` | 隔离原生服务调用的辅助进程 |

```powershell
.\dist\arm64\compat16.exe 'D:\LegacyApps\APP.EXE'
```

旧程序及其配套文件由使用者自行提供。控制台入口支持 `--help`。

打开 `compat16w.exe`，将程序拖入窗口，设置参数和工作目录后选择“运行”。关闭启动窗口不会结束已运行的程序。最近运行记录、设置和日志位于 `%LOCALAPPDATA%\Compat16`。

图形启动器为每个 DOS 程序提供一个可调整大小的窗口，用于文本和 VGA 显示。控制台启动器可加 `--dos-window` 启用相同的显示方式。`--local-dos-drive` 将工作目录映射为 DOS 盘根目录，单独使用时不能隔离程序对 Windows 的访问。Compat16 为 16 位和 32 位 DOS 客户端提供[内置 DPMI](verification/dpmi.md)，支持 DJGPP 程序。EWSnake 可直接启动，无需 `CWSDPMI.EXE`。

脚本可在 `PROGRAM` 前使用 `--command-tail TEXT` 保留空格和引号，此时请省略其他位置参数。用 `--working-directory PATH` 可将默认工作目录从程序所在文件夹改到其他位置。

美国英语程序可选 `--code-page 437`，简体中文程序可选 `--code-page 936`。如果程序会检查 DOS 7，可用 `--dos-version 7.00` 更改报告版本，默认为 5.00。

排查问题时，`--cpu-engine interpreter` 可关闭 JIT，`--no-jit-cache` 可关闭磁盘缓存，`--jit-stats` 可显示统计信息。

### 正确性验证

在 Windows 上运行 `.\scripts\verify.ps1`，默认执行 TLA+ 有限模型检查、Tear 属性测试、MSVC 测试和启动诊断。[验证说明](verification/README.md)列出了环境要求和单独保留的 Kani、Lean、Anneal 证明。[Win16 与 DOS 启动测试](verification/guests/README.md)使用原生 Windows 启动器，样本需另行选择下载。

### 可选的 PGO 优化

可按[英文步骤](#optional-profile-guided-optimization)安装分析工具，并分别使用 ARM64 和 AMD64 的真实工作负载采集数据。

分析工具只用于开发阶段。最终优化包保留普通构建的 Windows 目标和 CPU 基线，运行时兼容基线为 Windows 10 22H2；目标系统上的运行确认与编译检查分别进行。LLVM 的 Windows 分析写入器使用 ANSI 路径，收集所用的仓库路径需能由系统代码页表示。

### 安装与还原

编译完成后，在管理员 PowerShell 中运行以下命令。

```powershell
.\scripts\install.ps1
```

安装脚本会添加 Windows 旧程序启动入口。卸载时仅撤销安装后未被改动的文件和设置。

COM 的 Shell 打开命令按文件格式分派：DOS COM/MZ 和 Win16 程序交给 Compat16，使用 `.com` 扩展名的原生 PE 程序仍交给 Windows 执行。旧的 COM 打开命令会记录在安装凭据中；卸载时若仍属于该安装，则恢复原值。全局 `.exe` 关联保持原样。

```powershell
.\scripts\uninstall.ps1
```

ARM64 包包含与运行时一起构建的系统启动组件 `system/ntvdm64.dll`。安装脚本仅在系统缺少该模块时添加它，并记录哈希以供卸载。文件名和导出名遵循 Windows 启动接口；该组件属于 Compat16。

双击启动需要 Windows 提供旧程序启动回调。微软记录 Windows 10 ARM 不包含 `NtVdm64` 机制；后续 ARM64 版本的接口可用性和行为需实机核验。直接调用启动器不依赖系统集成。[微软说明](https://learn.microsoft.com/zh-cn/windows/win32/winprog64/application-installation)

项目许可见 [LICENSE](LICENSE)；沿用的数据、实现与依赖保留其各自适用的声明。
