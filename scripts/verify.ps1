# Run from a PowerShell with the repository's Rust MSVC toolchain on PATH.
[CmdletBinding()]
param(
    [ValidateSet('Native', 'All', 'Tla', 'Tear', 'Core', 'Anneal', 'Lean', 'Kani')]
    [string]$Suite = 'Native',
    [string]$TlaJar = $env:TLA2TOOLS_JAR,
    [switch]$BuildAnneal,
    [switch]$BuildLean,
    [switch]$BuildKani,
    [ValidateRange(1, 32)]
    [int]$Jobs = 2,
    [ValidatePattern('^[a-zA-Z0-9_][a-zA-Z0-9_:]*$')]
    [string[]]$Harness
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$results = Join-Path $root 'target\verification'
$image = 'compat16-anneal:0.2.0-alpha.18'

function Invoke-VerificationTool {
    param([string]$Tool, [string[]]$Arguments)
    & $Tool @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Tool exited with $LASTEXITCODE." }
}

function Test-StateModels {
    $source = Join-Path $root 'verification\tla'
    if ($TlaJar) {
        $jar = (Resolve-Path -LiteralPath $TlaJar).Path
        $tlc = 'java'
        $options = @('-XX:+UseParallelGC', '-jar', $jar)
    } else {
        $tlc = 'tlc'
        $options = @()
    }
    foreach ($name in 'Callbacks','TaskEvents','NestedCalls','CodeCache','Repeat','DpmiMemory') {
        # Keep counterexample traces and state files separate from source.
        $work = New-Item -ItemType Directory -Force -Path (Join-Path $results $name)
        foreach ($ext in 'tla','cfg') {
            Copy-Item -LiteralPath (Join-Path $source "$name.$ext") -Destination $work.FullName
        }
        Push-Location $work.FullName
        try {
            Write-Host "Checking $name"
            Invoke-VerificationTool $tlc ($options + @('-workers','2','-cleanup',"$name.tla"))
        } finally { Pop-Location }
    }
}

function Test-SignedBranch {
    # Every attempt gets an empty output directory. Never accept a stale receipt.
    $run = Join-Path $results ('anneal\' + [guid]::NewGuid().ToString('N'))
    $src = (New-Item -ItemType Directory -Path (Join-Path $run 'input') -Force).FullName
    $out = (New-Item -ItemType Directory -Path (Join-Path $run 'out')).FullName
    $unit = 'crates/cpu/src/signed_branch.rs'
    $files = @($unit, 'verification/anneal/Spec.lean', 'verification/anneal/Proof.lean',
               'verification/anneal/request.json')
    foreach ($file in $files) { Copy-Item -LiteralPath $file -Destination $src }
    $receipt = Join-Path $out 'receipt.json'
    Write-Host "Anneal receipt $receipt"
    Invoke-VerificationTool wslc @('run','--rm','--network','none',
        '-v',"$($src):/work:ro",'-v',"$($out):/out",$image)
    $report = Get-Content -LiteralPath $receipt -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($report.schema_version -ne 3 -or $report.status -ne 'selected_unit_verified' -or
        $report.taint_reasons.Count -ne 0 -or $report.audit.sorryDeclarations.Count -ne 0 -or
        $report.audit.theorem -cne 'Proof.verify' -or $report.audit.replayedDeclarations -lt 1 -or
        $report.scope.roots.Count -ne 1 -or $report.scope.roots[0] -cne 'less_or_equal' -or
        $report.sources.Count -ne 1 -or $report.sources[0].sha256 -ne (Get-FileHash $unit).Hash) {
        throw 'Anneal did not supply a clean selected-unit verification receipt.'
    }
    foreach ($file in $files) {
        $snapshot = Join-Path $src (Split-Path $file -Leaf)
        if ((Get-FileHash $snapshot).Hash -ne (Get-FileHash $file).Hash) {
            throw "Verification input changed during the run ($file)."
        }
    }
}

function Test-Lean {
    $leanImage = 'compat16-lean:4.35.0'
    if ($BuildLean) {
        Invoke-VerificationTool wslc @('build','-t',$leanImage,'verification/lean')
    }
    $src = Join-Path $root 'verification\lean'
    foreach ($file in 'Flags.lean','Division.lean') {
        Write-Host "Checking $file"
        $inputFile = Join-Path $src $file
        $hash = (Get-FileHash $inputFile).Hash
        Invoke-VerificationTool wslc @('run','--rm','--network','none',
            '-v',"$($src):/work:ro",$leanImage,$file)
        if ((Get-FileHash $inputFile).Hash -ne $hash) { throw "Lean input changed ($file)." }
    }
}

function Test-Kani {
    $kaniImage = 'compat16-kani:0.68.0'
    $volume = 'compat16-kani-cache-068'
    $container = @('run','--rm',
        '-v',"$root\Cargo.toml:/work/Cargo.toml:ro",
        '-v',"$root\Cargo.lock:/work/Cargo.lock:ro",
        '-v',"$root\crates:/work/crates:ro",
        '-v',"$root\verification\kani:/work/verification/kani:ro",
        '-v',"$($volume):/cache",'-e','CARGO_HOME=/cache/cargo',
        '-e','CARGO_TARGET_DIR=/cache/target','-e','CARGO_BUILD_JOBS=3')
    if ($BuildKani) {
        Invoke-VerificationTool wslc @('build','-t',$kaniImage,'verification/kani')
        Invoke-VerificationTool wslc @('volume','create',$volume)
        Invoke-VerificationTool wslc ($container + @($kaniImage,'cargo','fetch','--locked',
            '--target','x86_64-unknown-linux-gnu'))
    }
    $run = New-Item -ItemType Directory -Force -Path (Join-Path $results ('kani\' + [guid]::NewGuid().ToString('N')))
    $log = Join-Path $run.FullName 'verification.log'
    $inputs = @('Cargo.toml','Cargo.lock','crates\cpu\build.rs')
    $inputs += (Get-ChildItem 'crates\*\Cargo.toml' -File).FullName
    $inputs += (Get-ChildItem 'crates\cpu\src','crates\guest\src','verification\kani' -Recurse -File).FullName
    $hashes = Get-FileHash -LiteralPath $inputs
    $options = $container + @('--network','none','-e','CARGO_NET_OFFLINE=true',
       $kaniImage,'cargo','kani','-p','x86-cpu','--lib','--jobs',"$Jobs",'--output-format','terse')
    foreach ($filter in $Harness) { $options += @('--harness',$filter) }
    Write-Host "Kani log $log"
    & wslc @options 2>&1 | Tee-Object -FilePath $log
    if ($LASTEXITCODE -ne 0) { throw "Kani failed. See $log" }
    $summary = Select-String -Path $log -Pattern '^Complete - ([1-9]\d*) successfully verified harnesses, 0 failures, \1 total\.$'
    $checked = @(Select-String -Path $log -Pattern 'Checking harness (\S+)\.\.\.$' |
        ForEach-Object { $_.Matches[0].Groups[1].Value } | Sort-Object -Unique)
    if (@($summary).Count -ne 1 -or [int]$summary.Matches[0].Groups[1].Value -ne $checked.Count) {
        throw "Missing or inconsistent Kani results. See $log"
    }
    foreach ($filter in $Harness) {
        if (-not ($checked | Where-Object { $_.Contains($filter) })) { throw "No proof matched $filter." }
    }
    foreach ($hash in $hashes) {
        if ((Get-FileHash -LiteralPath $hash.Path).Hash -ne $hash.Hash) {
            throw "Verification input changed during the run ($($hash.Path))."
        }
    }
    $checked | Set-Content -LiteralPath (Join-Path $run.FullName 'harnesses.txt')
    $hashes | Export-Csv -LiteralPath (Join-Path $run.FullName 'inputs.csv')
}

if ($BuildAnneal -and $Suite -notin 'Anneal','Lean','All') { throw 'Select Anneal, Lean or All to build the image.' }
if ($BuildLean -and $Suite -notin 'Lean','All') { throw 'Select Lean or All to build the image.' }
if ($BuildKani -and $Suite -notin 'Kani','All') { throw 'Select Kani or All to build the image.' }
if ($Harness -and $Suite -ne 'Kani') { throw 'Select Kani to filter harnesses.' }
Push-Location $root
try {
    if ($Suite -in 'Tla','Native','All') { Test-StateModels }
    if ($Suite -in 'Tear','Native','All') {
        Invoke-VerificationTool cargo @('test','--locked','--manifest-path','verification/tear/Cargo.toml',
            '--target-dir','target')
    }
    if ($Suite -in 'Core','Native','All') {
        Invoke-VerificationTool cargo @('test','--locked','--lib','-p','guest-core','-p','x86-cpu',
            '-p','compat16-jit','-p','dos-kernel','-p','devices','-p','dpmi','-p','xms',
            '-p','graphics','-p','win16-abi','-p','runtime')
        Invoke-VerificationTool cargo @('test','--locked','-p','formats','--tests')
        # Pure host fixtures. Do not open an interactive desktop or download guests.
        Invoke-VerificationTool cargo @('test','--locked','--lib','-p','host-services','--',
            'windows::dos_terminal::tests','windowing::text::tests','windowing::context::tests',
            'windowing::tests','windows::vga_window::tests','windows::mouse::tests',
            'filesystem::tests::local_drive','windows::win16_io_trace::diagnostics_tests')
        & (Join-Path $PSScriptRoot 'test-guest-samples.ps1')
        # The contract tests compile a fake window platform alongside the
        # native types. Keep that assembly out of the caller's sample runner.
        Invoke-VerificationTool (Join-Path $PSHOME 'pwsh.exe') @('-NoProfile','-NonInteractive',
            '-File',(Join-Path $PSScriptRoot 'test-win16-startup-diagnostics.ps1'))
    }
    if ($BuildAnneal) { Invoke-VerificationTool wslc @('build','-t',$image,'verification/anneal') }
    if ($Suite -in 'Anneal','All') { Test-SignedBranch }
    if ($Suite -in 'Lean','All') { Test-Lean }
    if ($Suite -in 'Kani','All') { Test-Kani }
} finally { Pop-Location }
