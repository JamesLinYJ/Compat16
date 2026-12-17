# Compat16 正确性验证

在仓库根目录使用原生 Windows PowerShell 7、MSVC 和 Windows SDK。默认套件无需安装 Compat16，也无需第三方程序样本、Wine 或 WSL。

```powershell
.\scripts\verify.ps1
```

默认的 `-Suite Native` 依次运行 Tla、Tear 和 Core。任一步失败都会报错退出。用 `-Suite` 可单独重跑。[真实程序启动测试](guests/README.md)另外执行，避免常规验证下载旧程序或启动真实来宾。

| 命令 | 前提与范围 |
| --- | --- |
| `.\scripts\verify.ps1 -Suite Tla` | Java 21 和 TLC。可用 `-TlaJar C:\tools\tla2tools.jar` 或环境变量 `TLA2TOOLS_JAR` 指定 jar，否则调用 PATH 上的 `tlc`。本项目验证过 [TLA+ Tools 1.8.0](https://github.com/tlaplus/tlaplus/releases/tag/v1.8.0)。 |
| `.\scripts\verify.ps1 -Suite Tear` | Windows、MSVC、Windows SDK 和 [仓库固定的 Rust](../rust-toolchain.toml)。独立的 [Cargo.lock](tear/Cargo.lock) 固定 [Tear](https://github.com/anomalyco/tear/tree/49ae6e0ffd53700ff568c8b1d5ebf82318f3e148) 的 Rust 属性测试库。首次构建需下载依赖，后续可使用 Cargo 离线模式。 |
| `.\scripts\verify.ps1 -Suite Core` | 在 MSVC 环境中运行 CPU、JIT、内存、设备、DOS、DPMI、XMS、图形、Win16 ABI 和运行时的库测试，另含 formats 测试、选定的宿主测试、合成 ZIP 校验和启动诊断脚本。 |

## 有限模型

[TLC](https://docs.tlapl.us/using%3Atlc%3Astart) 将当前配置中的可达状态逐一检查。每个模型的配置和源码放在 [tla](tla/) 下。反例与状态文件写入 `target/verification/<模型名>`。修改运行时协议时，同步审查相关动作、边界和公平性假设。

| 模型 | 对照实现 | 边界及要检查的性质 |
| --- | --- | --- |
| [Callbacks](tla/Callbacks.tla) | [回调完成](../crates/runtime/src/win16_callback_scheduler_lifecycle.rs)、[终止清理](../crates/runtime/src/win16_callback_teardown.rs) | 同一注册最多三次有来源的调用。嵌套按栈顶返回，恢复和释放各最多一次，正常路径和取消后保留的回执合计最多确认一次。失败重试可停留在原状态。最终清空依赖于停止接收和可执行的清理动作最终成功。 |
| [TaskEvents](tla/TaskEvents.tla) | [WaitEvent](../crates/runtime/src/win16_task_event_wait.rs) | 两个目标，每个目标一次等待、最多两次投递。USER 就绪提示不会生成事件，重试不会重复消费。立即返回 0，让出后返回 255。假设持续可执行的恢复动作最终得到调度。 |
| [NestedCalls](tla/NestedCalls.tla) | [COM 等待](../crates/host/src/windows/win16_com_callback_waiter.rs)、[操作表](../crates/runtime/src/win16_com_operation_table.rs) | 最深三层的单条重入链。等待期间可处理嵌套请求，关闭后按内层优先结束。完成与取消互斥，确认一次。在服务弱公平的前提下检查进展。只覆盖 COM、DDE 和 OLE 共有的请求生命周期。 |
| [CodeCache](tla/CodeCache.tla) | [JIT 差分测试](../crates/cpu/src/tests/jit.rs) | 两个代码页、两种映射、每页两种内容。允许编译完成后延迟发布，执行时必须有权限、映射一致且两页内容都匹配。 |
| [Repeat](tla/Repeat.tla) | [批量访存](../crates/cpu/src/memory_access/repeat.rs)、[差分测试](../crates/cpu/src/tests/jit/acceleration.rs) | 将 REP MOVSB、REPE CMPSB 和 REPNE CMPSB 的批处理结果与逐元素执行对照。4 位索引映射至 8 个物理单元，12 组地址布局、3 种初始内存、双向、计数 0 到 5、每批 2 或 3 个元素。覆盖地址别名、回绕、只读单元、单步和提前终止，并在弱公平假设下检查进展。 |
| [DpmiMemory](tla/DpmiMemory.tla) | [页管理](../crates/runtime/src/dpmi_host/pages.rs)、[内存回归测试](../crates/runtime/src/dpmi_host/tests/memory.rs) | 两个嵌套 DOS 客户端、两个线性页和一个可映射的 DOS 块。检查按需清零、只读与别名、锁与引用计数、回调期间重新映射以及子进程退出后的隔离。 |

以上配置依次得到 788、392、78、1,480、8,516 和 18,252 个不同状态。模型是手写抽象。TLC 的结果只适用于所列范围，没有证明所有 Rust 路径与模型一致。模型反例应先转换为实际实现的回归测试。

## Windows 实现与 Guest 行为

- [ALU 和标志位](tear/tests/flags.rs) 直接编译 CPU 的内部实现。穷举 8 位输入对和进位，抽样检查 16 位及 32 位。独立计算结果、六个状态位、保留位，并覆盖 JLE 和 JG 的八种标志组合。
- [来宾分支](tear/tests/branch.rs) 在同一地址改写代码，比较 8、16、32 位 CMP 后的 16 种短条件跳转。另测 LOOP、LOOPE、LOOPNE、JCXZ 和 JECXZ 的地址宽度、计数回绕和标志位保留。两种引擎分别与独立预期值对照。JIT 指令计数无法单独证明每条跳转均由 JIT 执行。
- [加速路径](../crates/cpu/src/tests/jit/acceleration.rs) 检查双向字符串指令、部分完成后故障、A20 别名、自修改代码、分页诊断取指和实模式切入保护模式的首次远跳转。性能测试独立运行，详见[测量方法](performance.md)。
- [状态序列](tear/tests/state.rs) 检查回调队列容量、FIFO、拒绝和关闭，检查宿主对象引用失效，以及 DOS 内存的所有权、区间和回收。队列测试按生成的顺序调用两个发送端，没有枚举所有原生线程交错。
- [GDI 句柄](../crates/runtime/src/win16_gdi_handle_tests.rs) 耗尽可分配的 WORD，复用旧值，检查延迟到达的清理只影响原对象别名。

固定随机种子可重复一轮测试。Tear 输出失败令牌后，只运行令牌对应的单个属性。下面用分支测试示例说明。

```powershell
$env:PBT_SEED = '160016'
.\scripts\verify.ps1 -Suite Tear
Remove-Item Env:PBT_SEED

$env:PBT_REPLAY = '<替换为失败输出中的 tpbt2_ 令牌>'
cargo test --locked --manifest-path verification/tear/Cargo.toml --target-dir target --test branch signed_branch_after_code_rewrite
Remove-Item Env:PBT_REPLAY
```

## 单独保留的证明源码

以下套件使用 Linux 版工具链。Windows 默认验证不会运行它们。清理项目镜像和 Kani 缓存后，重跑需显式重建，首次构建需要网络和数 GiB 磁盘空间。保留的历史回执只对应当时的源码快照。需要重建时使用装有 `wslc` 的 x64 Windows 环境。

| 可选命令 | 范围 |
| --- | --- |
| `.\scripts\verify.ps1 -Suite Kani -BuildKani` | [Kani](kani/cpu.rs) 对实际 Rust 代码的符号输入做有界检查，包括部分寄存器、运算与标志、移位、调整、乘除及指令执行路径。各验证函数中的前提、循环展开界限和已定义标志掩码限定了结论。可用 `-Harness` 筛选，日志和源码摘要在 `target/verification/kani`。 |
| `.\scripts\verify.ps1 -Suite Lean -BuildAnneal -BuildLean` | [Flags.lean](lean/Flags.lean) 检查 8、16、32 位加减和比较的位向量恒等式及低字节奇偶性。[Division.lean](lean/Division.lean) 检查商的范围、写回、余数和极值。这里证明的是数学规格，未连接到 Rust 编译结果。 |
| `.\scripts\verify.ps1 -Suite Anneal -BuildAnneal` | 检查下述单函数证明。 |

已有相应镜像和缓存时可省略构建开关。`-Suite All` 还会运行这三套可选验证。

### Anneal 证明边界

[Anneal 0.2.0-alpha.18](https://github.com/google/anneal/blob/anneal-v0.2.0-alpha.18/docs/alpha.md) 使用其固定的 Linux Rust 编译器和 Lean 工具链。容器以普通用户运行，正式验证关闭网络，只读挂载输入。首次构建的上下文限定在 [anneal](anneal/) 目录。

脚本将 [生产源码](../crates/cpu/src/signed_branch.rs) 连同 [请求](anneal/request.json)、[规约](anneal/Spec.lean) 和 [证明](anneal/Proof.lean) 快照到独立目录。对每组 ZF、SF、OF 布尔值，证明条件判断终止且等价于“严格大于条件不成立”。脚本要求回执覆盖指定函数、源码哈希一致、无污染标记、无 `sorry` 且已执行内核重放。回执路径为 `target/verification/anneal/<运行编号>/out/receipt.json`。

这是实验性的单函数证明，目标为 `x86_64-unknown-linux-gnu`。标志位的来源、指令解码、JIT 生成的机器码、Windows 二进制和实际程序兼容性都在证明范围之外。真实应用的图形、交互、时序和 ARM64 行为还需要单独验收。
