# 内置 DPMI

Compat16 在每台 DOS 虚拟机内提供 DPMI。运行 DJGPP 程序无需另放 `CWSDPMI.EXE`，也无需安装 Windows 驱动。可以直接使用图形启动器，或在 PowerShell 中执行下列命令。

```powershell
.\compat16.exe --dos-window --cpu-engine jit 'D:\DOS\APP.EXE'
.\compat16.exe --dos-window --cpu-engine interpreter 'D:\DOS\APP.EXE'
```

若需写文件，先为程序准备独立工作目录。可用 `--local-dos-drive` 将工作目录映射为 DOS 盘根目录。这项设置控制路径解释，无法隔离 Windows 进程权限。只运行来源可信的程序。

## 客户端接口

程序通过 INT 2Fh 的 1687h 查询宿主，再远调用返回的入口。入口支持 16 位和 32 位客户端。1687h 和 INT 31h 的 0400h 均报告 0100h，0401h 用 007Dh 标识可选能力。版本号描述程序可查询的接口，尚未通过完整的 DPMI 1.0 一致性认证。覆盖范围依据 [DPMI 的功能清单](https://www.delorie.com/djgpp/doc/dpmi/ch5.n.html) 整理。

| INT 31h 功能 | 实现与范围 |
| --- | --- |
| 0000h 至 000Fh | 分配、查询和修改描述符，处理别名、特定选择子和批量读写。每个客户端拥有独立 LDT。 |
| 0100h 至 0102h | 用 DOS 内存管理器分配、调整和释放常规内存，维护段和选择子。 |
| 0200h 至 0205h、0210h 至 0213h | 实模式和保护模式向量、异常处理程序、旧式与扩展异常帧。 |
| 0300h 至 0306h | 模拟实模式中断与远调用、回调、状态保存入口和原始模式切换。状态保存入口所需的额外缓冲区长度为零。 |
| 0400h、0401h | 版本、当前虚拟中断控制器基址、能力和宿主信息。 |
| 0500h 至 050Bh | 分配、调整、释放、查询内存，保留线性地址、提交页面、转换映射、页属性和内存统计。 |
| 0600h 至 0604h、0702h、0703h | 页面锁计数、常规内存分页提示、页大小和丢弃。页面驻留在虚拟机内，未实现磁盘换页。 |
| 0800h、0801h | 将已登记的高位模拟显存映射到客户端地址，按引用释放。普通 RAM、其他客户端内存和主机设备地址不可用。 |
| 0900h 至 0902h | 读取和改变虚拟中断使能状态。 |
| 0B00h 至 0B03h | 四个虚拟调试寄存器槽位，设置、查询、复位和清除观察点。 |
| 0C00h、0C01h | 驻留服务提供程序、后续客户端启动和退出回调。支持范围受 DOS 驻留内存保留规则约束。 |
| 0D00h 至 0D03h | 同一虚拟机内的命名共享内存与锁。互斥冲突和嵌套 EXEC 引起的死锁通过错误码报告。 |
| 0E00h、0E01h | 虚拟协处理器状态和模拟控制。 |

未识别的 INT 31h 请求（包括未提供的厂商扩展）设置进位标志并返回 8001h。宿主没有承诺所有 CPU 异常都能恢复执行。不能将本机设备、Windows 进程内存或跨虚拟机共享对象映射给客户端。

## 内存与图形

- [宿主](../crates/runtime/src/dpmi_host.rs)为每台机器保留 64 MiB 的 DPMI 地址空间。最多同时保留 16 个嵌套客户端，每个客户端的描述符表和栈合计占用 128 KiB。其余 62 MiB 由分配器管理。每个客户端有 128 个回调槽。
- [分配器](../crates/dpmi/src/allocator.rs)在准备好新存储后才提交块和句柄变化。按 4 KiB 页切分，保留和提交分开处理。移动稀疏块只复制已提交的私有数据，另行转移别名、访问标记和锁。内存统计按虚拟机分配额度计算，不能用来估计 Windows 工作集。
- [页管理](../crates/runtime/src/dpmi_host/pages.rs)检查客户端、权限和别名。写入跨页返回缓冲区前预检全部目标页。嵌套回调返回时再次检查映射。常规内存别名会固定所引用的 DOS 块。
- 客户端可通过 VBE 4F01h 查询显存物理基址，用 4F02h 选择线性模式，再用 0800h 或 0508h 建立映射。[线性窗口](../crates/devices/src/vga/linear.rs)与旧式 VGA 分银行窗口共用 4 MiB 显存。连续写入可直接复制一个字节区间。保留旧版 256 字节控制器查询，显式传入 `VBE2` 时填充 512 字节扩展信息。支持 640×480、800×600、1024×768 下的 8 位调色板和 RGB565。未提供 VBE 4F0Ah 可复制保护模式代码、第二调色板或精确的垂直回扫时序。详见 [VBE 2.0 标准](https://www.phatcode.net/res/221/files/vbe20.pdf)。

## 复现

在原生 Windows MSVC 环境中从仓库根目录运行。真实程序需要先按[样本说明](guests/README.md)准备并校验文件。

```powershell
cargo test --locked -p runtime --lib dpmi_host
.\scripts\verify.ps1 -Suite Native
.\scripts\test-guests.ps1 -Name ewsnake -Engine both -RequireReady
.\scripts\test-guests.ps1 -DpmiTools -Engine both -RequireReady
```

[内存回归](../crates/runtime/src/dpmi_host/tests/memory.rs)覆盖跨页缓冲区、页面锁、部分页、未提交地址和嵌套重映射。[图形回归](../crates/runtime/src/dpmi_host/tests/video.rs)运行小型 DOS 程序，核对两种引擎提交给显示端的帧。[有界模型](tla/DpmiMemory.tla)检查两个客户端、两个线性页和一个 DOS 内存块，结论仅适用于这些状态。真实样本的启动与输出检查不能代替逐个程序的交互验收。
