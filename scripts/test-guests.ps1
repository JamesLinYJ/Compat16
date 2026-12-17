#Requires -Version 7.0
# Noninteractive local diagnostics. Only the staged MSVC launcher is started by Windows.
[CmdletBinding()]
param(
    [string[]]$Name,
    [ValidateSet('jit','interpreter','both')][string]$Engine = 'both',
    [ValidateSet('console','gui')][string]$Launcher = 'console',
    [ValidateRange(1,100000000)][int]$InstructionLimit = 35000000,
    [ValidateRange(6,120)][int]$TimeoutSeconds = 65,
    [string]$RuntimeDirectory,
    [string]$SevenZip = '7z.exe',
    [switch]$TraceInstructions,
    [switch]$CompleteWin16Trace,
    [ValidatePattern('^(?:0x[0-9a-fA-F]+|[0-9]+):(?:0x[0-9a-fA-F]+|[0-9]+)$')][string]$WatchMemory,
    [switch]$WithoutCompanions,
    [switch]$WindowFixture,
    [switch]$DpmiTools,
    [switch]$RequireReady,
    [switch]$Fetch,
    [switch]$VerifyOnly
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (-not $IsWindows) { throw 'Native Windows is required.' }
$root = Split-Path -Parent $PSScriptRoot
$helpers = Join-Path $PSScriptRoot 'win16-startup'
Import-Module (Join-Path $helpers 'guest-samples.psm1') -Force
Import-Module (Join-Path $helpers 'pfe-evidence.psm1') -Force
if ($WindowFixture) {
    if ($DpmiTools) { throw 'DPMI tools and window fixtures run separately.' }
    if ($Name -or $Fetch -or $VerifyOnly -or $WithoutCompanions) { throw 'Window fixtures run separately from the sample catalog.' }
    $selected = @('keywait','keypoll') | ForEach-Object {
        [pscustomobject]@{ id = $_; format = 'com'; display = 'text 80x25' }
    }
} else {
    $catalogPath = if ($DpmiTools) {
        if ($Launcher -ne 'console') { throw 'DPMI tools check the console output.' }
        # The compressed Lzip executable spends over 35M instructions in its loader.
        if (-not $PSBoundParameters.ContainsKey('InstructionLimit')) { $InstructionLimit = 65000000 }
        if (-not $PSBoundParameters.ContainsKey('TimeoutSeconds')) { $TimeoutSeconds = 120 }
        Import-Module (Join-Path $helpers 'dpmi-input.psm1') -Force
        'verification/guests/dpmi.json'
    } else { 'verification/guests/catalog.json' }
    $catalog = Get-Content -LiteralPath (Join-Path $root $catalogPath) -Raw | ConvertFrom-Json
    foreach ($id in $Name) { if ($id -notin $catalog.id) { throw "Unknown guest '$id'." } }
    $selected = @($catalog | Where-Object { -not $Name -or $_.id -in $Name })
    $cache = [IO.Directory]::CreateDirectory((Join-Path $root '.dev/guests')).FullName
    $samples = @{}
    foreach ($sample in $selected) {
        $samples[$sample.id] = Get-GuestFiles $sample $cache $Fetch $SevenZip
        if ($sample.PSObject.Properties['builtinDpmi'] -and $sample.builtinDpmi -and
            ($samples[$sample.id].Count -ne 1 -or $sample.PSObject.Properties['companions'])) {
            throw "Built-in DPMI probes must start from a standalone executable."
        }
        if (-not $WithoutCompanions -and $sample.PSObject.Properties['companions']) {
            foreach ($companion in $sample.companions) {
                $extra = Get-GuestFiles $companion $cache $Fetch $SevenZip
                foreach ($leaf in $extra.Keys) { $samples[$sample.id].Add($leaf, $extra[$leaf]) }
            }
        }
        Write-Verbose "Verified $($sample.id)"
    }
    if ($VerifyOnly) { Write-Host "Verified $($samples.Count) samples. Nothing launched."; return }
}

$arch = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
if ($arch -notin 'x64','arm64' -or $arch -ne [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture.ToString()) {
    throw 'Choose a native x64 or ARM64 PowerShell.'
}
if (-not $RuntimeDirectory) { $RuntimeDirectory = Join-Path $root "dist/$arch" }
$RuntimeDirectory = (Resolve-Path -LiteralPath $RuntimeDirectory).Path
$machine = if ($arch -eq 'x64') { 0x8664 } else { 0xaa64 }
$batch = Join-Path $root ('target/verification/guests/' + [guid]::NewGuid().ToString('N').Substring(0,12))
Add-Type -Path @("$helpers/ContainedProcess.cs","$helpers/PrivateDesktop.cs","$helpers/WindowReadiness.cs","$helpers/DosWindowFixture.cs")
if ($WindowFixture) {
    $samples = @{}
    foreach ($sample in $selected) {
        $code = [Compat16.PfeProbe.DosWindowFixture]::Program($sample.id -eq 'keypoll')
        $samples[$sample.id] = @{ ([Compat16.PfeProbe.DosWindowFixture]::Name) = $code }
    }
}

function Grant-ProbeAccess([string]$Path, $Identity, [string]$Access) {
    $acl = Get-Acl -LiteralPath $Path
    $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
        $Identity,$Access,'ContainerInherit,ObjectInherit','None','Allow'))
    Set-Acl -LiteralPath $Path -AclObject $acl
}

function Invoke-GuestProbe($Sample, [string]$Cpu) {
    $dir = (New-Item -Path (Join-Path $batch "$($Sample.id)-$Cpu") -ItemType Directory).FullName
    $work = (New-Item -ItemType Directory -Path "$dir/work").FullName
    $profilePath = (New-Item -ItemType Directory -Path "$dir/profile").FullName
    $log = (New-Item -ItemType Directory -Path "$dir/log").FullName
    $files = $samples[$Sample.id]
    foreach ($file in $files.Keys) { [IO.File]::WriteAllBytes((Join-Path $work $file), $files[$file]) }
    $program = Join-Path $work (@($files.Keys)[0])
    $win = $env:SystemRoot
    $childEnv = @("SystemRoot=$win","WINDIR=$win","SystemDrive=$env:SystemDrive","PATH=$bin;$win\System32;$win",
        "USERPROFILE=$profilePath","HOME=$profilePath","TEMP=$profilePath","TMP=$profilePath",
        "APPDATA=$profilePath","LOCALAPPDATA=$profilePath","ProgramData=$profilePath","COMSPEC=$win\System32\cmd.exe")
    $stdout = "$log/stdout.txt"; $stderr = "$log/stderr.txt"
    $failure = "$log/failure.txt"; $services = "$log/services.txt"
    $win16 = $Sample.format -eq 'ne'
    $expected = if (-not $win16 -and -not $DpmiTools) { "DISPLAY painted $($Sample.display)" }
    # Bounded tracing preserves the startup prefix and live WM_NULL callbacks.
    # Polling games can otherwise emit many MiB of PeekMessage before the probes.
    $trace = if (-not $win16) { '--trace-dos-services' }
        elseif ($CompleteWin16Trace) { '--trace-win16-io-complete' }
        else { '--trace-win16-io' }
    $options = @('--local-dos-drive','--no-jit-cache','--jit-stats','--cpu-engine',$Cpu,
        '--max-instructions',"$InstructionLimit",$trace,$services,$program)
    # Instruction tracing intentionally suppresses the runtime's multi-instruction JIT.
    if ($TraceInstructions -or $WatchMemory) { $options = @('--trace-file',$failure) + $options }
    if ($WatchMemory) { $options = @('--watch-memory',$WatchMemory) + $options }
    $outputs = @($stdout,$stderr,$failure,$services)
    $executable = if ($Launcher -eq 'gui') { 'compat16w.exe' } else { 'compat16.exe' }
    # Exercise the GUI's default window policy without an explicit switch.
    if ($DpmiTools) {
        $childEnv += 'TZ=UTC0'
        $options += @(New-DpmiTestInput $Sample.id $work)
    }
    elseif (-not $win16 -and $Launcher -eq 'console') { $options = @('--dos-window') + $options }

    $desktop = [Compat16.PfeProbe.PrivateDesktop]::new()
    try {
        # Windows derives the process TEMP directory from the supplied LOCALAPPDATA.
        [void][IO.Directory]::CreateDirectory("$profilePath/Packages/$($desktop.Name.ToLowerInvariant())/AC/Temp")
        Grant-ProbeAccess $bin $desktop.Identity 'ReadAndExecute'
        foreach ($folder in $work,$profilePath,$log) { Grant-ProbeAccess $folder $desktop.Identity 'Modify' }
        $windows = [Compat16.PfeProbe.NativeWindowPlatform]::new($desktop.Handle)
        $fixture = if ($WindowFixture) { [Compat16.PfeProbe.DosWindowFixture]::new($desktop) }
        $probe = [Compat16.PfeProbe.WindowReadiness]::new($windows)
        $timer = [Diagnostics.Stopwatch]::StartNew()
        $sequence = [Func[long]]{ if ($win16) { Get-PfeTraceSequence (Get-PfeLiveTrace $services) } else { 0L } }
        $observe = [Func[IntPtr,int]]{
            param([IntPtr]$job)
            if ($DpmiTools) { return 0 }
            $snapshot = Get-PfeLiveTrace $services
            if ($WindowFixture) {
                $fixture.Step($job, $snapshot)
                return 0
            }
            if (($win16 -and -not (Get-GuestMessageLoop $snapshot)) -or
                (-not $win16 -and $snapshot -cnotmatch ('(?m)^' + [regex]::Escape($expected) + '\r?\n'))) {
                [void]$windows.Snapshot($job)
                return 0
            }
            $probe.Observe($job,$timer.ElapsedMilliseconds,$true,$sequence)
        }
        $run = [Compat16.PfeProbe.ContainedProcess]::RunOnDesktop(
            (Join-Path $bin $executable),$options,$work,$childEnv,$outputs,$TimeoutSeconds,$observe,$desktop.Name,$desktop.Sid)
        if (-not $run.ProcessTreeCleaned) { throw 'Native job cleanup failed.' }
    } finally { $desktop.Dispose() }

    $size = 0L
    foreach ($path in $outputs) {
        if (Test-Path -LiteralPath $path -PathType Leaf) { $size += (Get-Item -LiteralPath $path).Length }
    }
    $serviceText = Get-PfeLiveTrace $services
    $errors = Get-PfeLiveTrace $stderr
    $failureText = Get-PfeLiveTrace $failure
    $evidence = if ($win16) {
        Get-PfeStartupEvidence -SourceVerified $true -Run $run -WindowProbe $probe -Services $serviceText -Stderr $errors -FailureTrace $failureText -OutputBytes $size -AllowPeekWait
    }
    $diagnostic = [regex]::Match($errors, '(?m)^.*?\[(?:(?:critical|error)/|warn/execution_limit\])[^\n]+').Value.Trim()
    $frames = @([regex]::Matches($serviceText, '(?m)^DISPLAY painted (text|vga) \d+x\d+\r?\n') |
        ForEach-Object { $_.Value.Trim() } | Sort-Object -Unique)
    $dosDisplay = @($windows.LastOwned | Where-Object { $_.IsFrame -and $_.ClassName -cmatch '^VdmDisplayWindow_\d+$' })
    $dpmi = if ($Sample.PSObject.Properties['builtinDpmi'] -and $Sample.builtinDpmi) {
        $calls = [regex]::Matches($serviceText,'(?m)^#\d+ INT31 request AX=([A-F0-9]{4}) .+\r?\n')
        $failedCalls = @($calls | Where-Object { $_.Value -match ' return AX=[0-9A-F]{4} .* CF=1' } |
            ForEach-Object { $_.Groups[1].Value })
        $functions = @($calls | ForEach-Object { $_.Groups[1].Value } | Sort-Object -Unique)
        $allocated = $serviceText -cmatch '(?m)^#\d+ INT31 request AX=050[14] .* return .* CF=0\r?$'
        $simulated = $serviceText -cmatch '(?m)^#\d+ INT31 request AX=0300 .* real AX='
        $exec = $serviceText -cmatch '(?m)^#\d+ INT21 request AX=4B'
        [pscustomobject]@{
            observedCalls = $calls.Count; functions = $functions; failures = $failedCalls
            allocatedMemory = $allocated; realModeCalls = $simulated; externalExec = $exec
            passed = $allocated -and $simulated -and -not $exec -and $failedCalls.Count -eq 0
        }
    }
    $outputMatches = $DpmiTools -and $size -le 8MB -and
        [string]::Equals((Get-PfeLiveTrace $stdout),'COMPAT16-DPMI-4950',[StringComparison]::Ordinal)
    $status = if ($size -gt 8MB) { 'output-limit' }
        elseif ($win16 -and $evidence.accepted) { 'guest-message-loop' }
        elseif ($diagnostic -match 'warn/execution_limit') { 'instruction-limit' }
        elseif ($diagnostic) { 'runtime-diagnostic' }
        elseif ($dpmi -and -not $dpmi.passed) { 'dpmi-failed' }
        elseif ($DpmiTools -and $run.StopReason -eq 'exited' -and $run.ExitCode -eq 0 -and $outputMatches) {
            if ($dpmi) { 'dpmi-output-verified' }
            elseif ($serviceText -match 'INT31 request' -or $serviceText -notmatch 'INT21 request AX=4C00') { 'control-failed' }
            else { 'dos-control-verified' }
        }
        elseif ($DpmiTools -and $run.StopReason -eq 'exited') { 'dpmi-output-failed' }
        elseif ($WindowFixture -and $fixture.Stage -eq 4 -and $run.StopReason -eq 'exited' -and $run.ExitCode -eq 0) { 'dos-window-closed' }
        elseif (-not $win16 -and $run.WindowReadinessObserved -and $expected -cin $frames -and
            $dosDisplay.Count -eq 1 -and $probe.VisibleFrameCount -eq 1 -and
            $probe.Probes.Count -eq 2) { 'dos-frame-responsive' }
        elseif ($run.WindowReadinessObserved) { 'native-window-only' }
        elseif ($run.StopReason -eq 'exited') { 'early-exit' }
        else { $run.StopReason }
    [pscustomobject]@{
        id = $Sample.id; format = $Sample.format; engine = $Cpu; status = $status
        instructionTrace = ($TraceInstructions -or [bool]$WatchMemory)
        archiveSha256 = if (-not $WindowFixture) { $Sample.sha256 }
        windowFixtureStage = if ($WindowFixture) { $fixture.Stage }
        traceMode = $trace; watchMemory = $WatchMemory
        guestFiles = @($files.Keys); launcher = $executable
        builtinDpmi = $dpmi
        outputMatches = $outputMatches
        stop = $run.StopReason; exit = $run.ExitCode; ms = $run.ElapsedMilliseconds
        cleaned = $run.ProcessTreeCleaned; instructionLimit = $InstructionLimit; timeoutSeconds = $TimeoutSeconds
        windows = @($windows.LastOwned | Select-Object ClassName,Caption,Width,Height,Enabled,Dialog,IsFrame)
        frames = $frames; expectedFrame = $expected
        probes = @($probe.Probes.ToArray()); win16 = $evidence; diagnostic = $diagnostic
        messageLoop = if ($win16) { Get-GuestMessageLoop $serviceText }
        lastService = ($serviceText.TrimEnd() -split '\r?\n')[-1]
    }
}

$cpus = if ($Engine -eq 'both') { 'jit','interpreter' } else { $Engine.ToLowerInvariant() }
$results = [Collections.Generic.List[object]]::new()
Write-Host "Native $arch diagnostics in $batch"
$bin = (New-Item -Path (Join-Path $batch 'bin') -ItemType Directory -Force).FullName
$hashes = [ordered]@{}
try {
    foreach ($leaf in 'compat16.exe','compat16w.exe','compat16.dll','compat16host.exe') {
        $source = Join-Path $RuntimeDirectory $leaf
        if ($leaf -eq 'compat16.dll' -and -not (Test-Path -LiteralPath $source)) {
            $source = Join-Path $RuntimeDirectory 'engine.dll'
        }
        $file = Join-Path $bin $leaf
        [IO.File]::Copy($source, $file, $false)
        $hashes[$leaf] = (Get-FileHash -LiteralPath $file).Hash
        $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($file))
        try {
            $reader.BaseStream.Position = 60
            $reader.BaseStream.Position = $reader.ReadUInt32()
            if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne $machine) {
                throw "Runtime architecture mismatch for $leaf."
            }
        } finally { $reader.Dispose() }
    }
    $hashes | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $batch 'runtime.json')
    foreach ($sample in $selected) {
        foreach ($cpu in $cpus) {
            $report = Invoke-GuestProbe $sample $cpu
            $results.Add($report)
            ConvertTo-Json -InputObject $results.ToArray() -Depth 8 | Set-Content -LiteralPath "$batch/results.json"
            Write-Host ("{0,-11} {1,-12} {2,-22} {3,6} ms   {4}" -f $report.id,$cpu,$report.status,$report.ms,$report.windows.Count)
        }
    }
} finally {
    # Keep hashes and logs, not a fresh copy of the host binaries for every run.
    # Only the four files created above can be deleted. Never traverse guest files.
    if ((Get-Item -LiteralPath $bin).Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw 'Unexpected link at the staging directory.'
    }
    foreach ($leaf in $hashes.Keys) {
        $copy = Join-Path $bin $leaf
        if ((Get-FileHash -LiteralPath $copy).Hash -cne $hashes[$leaf]) { throw "Staged runtime changed ($leaf)." }
        Remove-Item -LiteralPath $copy
    }
    [IO.Directory]::Delete($bin,$false)
}
if ($RequireReady -or $WindowFixture) {
    $failed = @($results | Where-Object { $_.status -notin 'guest-message-loop','dos-frame-responsive','dos-window-closed','dpmi-output-verified','dos-control-verified' })
    if ($failed.Count) { throw "$($failed.Count) startup checks failed. See $batch/results.json" }
}
