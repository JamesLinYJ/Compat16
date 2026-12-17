#Requires -Version 7.0
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Assert-GuestMetadata($Entry) {
    if ($Entry.size -lt 1 -or $Entry.size -gt 2MB -or $Entry.sha256 -notmatch '^[a-f0-9]{64}$') {
        throw 'Invalid guest size or SHA-256 in the catalog.'
    }
}

function Read-GuestBytes([IO.Stream]$Stream, [int]$Size, [string]$Sha256) {
    $reader = [IO.BinaryReader]::new($Stream)
    try {
        if ($Size -lt 1 -or $Size -gt 2MB) { throw 'Guest input exceeds its size bound.' }
        $bytes = $reader.ReadBytes($Size)
        if ($bytes.Length -ne $Size -or $Stream.ReadByte() -ne -1) { throw 'Guest input size mismatch.' }
    } finally { $reader.Dispose() }
    $sha = [Security.Cryptography.SHA256]::Create()
    try { $digest = [BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-', '') }
    finally { $sha.Dispose() }
    if ($digest -ine $Sha256) { throw 'Guest input SHA-256 mismatch.' }
    return ,$bytes
}

function Get-GuestArchive($Sample, [string]$Cache, [bool]$Fetch) {
    $archive = Join-Path $Cache ($Sample.id + '.zip')
    if (Test-Path -LiteralPath $archive) {
        return ,(Read-GuestBytes ([IO.File]::OpenRead($archive)) $Sample.size $Sample.sha256)
    }
    if (-not $Fetch) { throw "Missing $archive. Use -Fetch to download the selected pinned samples." }
    $uri = [uri]$Sample.url
    if ($uri.Scheme -ne 'https' -or $uri.Host -notin 'www.lancaster.ac.uk','win16.page','www.ibiblio.org') {
        throw 'Unexpected sample origin.'
    }
    $client = [Net.Http.HttpClient]::new()
    try {
        $client.Timeout = [TimeSpan]::FromSeconds(45)
        $client.MaxResponseContentBufferSize = $Sample.size
        $content = $client.GetByteArrayAsync($uri).GetAwaiter().GetResult()
        $bytes = Read-GuestBytes ([IO.MemoryStream]::new($content, $false)) $Sample.size $Sample.sha256
        $output = [IO.File]::Open($archive, [IO.FileMode]::CreateNew)
        try { $output.Write($bytes, 0, $bytes.Length) } finally { $output.Dispose() }
        return ,$bytes
    } finally { $client.Dispose() }
}

function Read-ImplodedMember($File, $Sample, [string]$Cache, [string]$SevenZip) {
    # These four ZIPs use PKZIP method 6. Never let an extractor write archive paths.
    $tool = Get-Command $SevenZip -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $tool -and $SevenZip -eq '7z.exe') {
        $tool = Get-Command (Join-Path $env:ProgramFiles '7-Zip/7z.exe') -CommandType Application -ErrorAction SilentlyContinue
    }
    if (-not $tool) { throw "The '$($Sample.id)' ZIP uses Implode compression. Pass -SevenZip with a trusted 7z.exe path." }
    $info = [Diagnostics.ProcessStartInfo]::new($tool.Source)
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $archive = Join-Path $Cache ($Sample.id + '.zip')
    foreach ($arg in 'x','-so','-tzip','--',$archive,$File.path) { $info.ArgumentList.Add($arg) }
    $lock = [IO.File]::OpenRead($archive)
    $process = $null
    try {
        if ($lock.Length -ne $Sample.size -or (Get-FileHash -InputStream $lock).Hash -ine $Sample.sha256) {
            throw 'Archive changed before extraction.'
        }
        $process = [Diagnostics.Process]::Start($info)
        $bytes = Read-GuestBytes $process.StandardOutput.BaseStream $File.size $File.sha256
        if (-not $process.WaitForExit(5000) -or $process.ExitCode -ne 0) { throw '7-Zip failed.' }
        return ,$bytes
    } finally {
        $lock.Dispose()
        if ($null -ne $process) {
            if (-not $process.HasExited) { $process.Kill() }
            $process.Dispose()
        }
    }
}

function Assert-GuestFormat([byte[]]$Image, [string]$Format) {
    $mz = $Image.Length -ge 64 -and [BitConverter]::ToUInt16($Image,0) -eq 0x5a4d
    if ($Format -eq 'com') {
        if ($mz -or $Image.Length -gt 65280) { throw 'Unexpected COM image.' }
        return
    }
    if (-not $mz) { throw 'Missing MZ header.' }
    $off = [long][BitConverter]::ToUInt32($Image, 60)
    $magic = if ($off -ge 64 -and $off + 2 -le $Image.Length) { [Text.Encoding]::ASCII.GetString($Image, $off, 2) }
    if ($Format -eq 'mz') {
        if ($magic -in 'PE','NE','LE','LX') { throw 'Expected a DOS MZ application.' }
        return
    }
    if ($Format -ne 'ne' -or $magic -cne 'NE' -or $off + 64 -gt $Image.Length -or
        $Image[$off+54] -ne 2 -or ([BitConverter]::ToUInt16($Image,$off+12) -band 0x8000)) {
        throw 'Expected a 16-bit Windows NE application.'
    }
}

function Get-GuestFiles($Sample, [string]$Cache, [bool]$Fetch, [string]$SevenZip) {
    if ($Sample.id -cnotmatch '^[a-z0-9]{1,16}$' -or $Sample.files.Count -eq 0) { throw 'Invalid catalog entry.' }
    Assert-GuestMetadata $Sample
    foreach ($file in $Sample.files) { Assert-GuestMetadata $file }
    $archive = Get-GuestArchive $Sample $Cache $Fetch
    $zip = [IO.Compression.ZipArchive]::new([IO.MemoryStream]::new($archive, $false))
    $result = [ordered]@{}
    try {
        foreach ($file in $Sample.files) {
            $entries = @($zip.Entries | Where-Object { $_.FullName -ceq $file.path })
            if ($entries.Count -ne 1 -or $entries[0].Length -ne $file.size) { throw 'Unexpected archive directory.' }
            $leaf = $entries[0].Name
            if ($leaf -notmatch '^[a-z0-9_]{1,8}\.(exe|com|dat|lev|cfg)$' -or $result.Contains($leaf)) {
                throw 'Unexpected member name.'
            }
            $bytes = if ($Sample.PSObject.Properties['implode'] -and $Sample.implode) {
                ,(Read-ImplodedMember $file $Sample $Cache $SevenZip)
            } else { ,(Read-GuestBytes $entries[0].Open() $file.size $file.sha256) }
            if ($result.Count -eq 0) { Assert-GuestFormat $bytes $Sample.format }
            $result.Add($leaf,$bytes)
        }
    } finally { $zip.Dispose() }
    return $result
}

Export-ModuleMember -Function Get-GuestFiles
