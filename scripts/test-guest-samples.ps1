#Requires -Version 7.0
# No network, external extractor, guest execution or access to the user's sample cache.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
Import-Module (Join-Path $PSScriptRoot 'win16-startup/guest-samples.psm1') -Force

$root = Split-Path -Parent $PSScriptRoot
$folder = Join-Path $root ('target/verification/zip-' + [guid]::NewGuid().ToString('N'))
$archive = Join-Path $folder 'sample.zip'

function New-SampleFixture([byte[]]$Data, [int]$Count = 1) {
    $zip = [IO.Compression.ZipArchive]::new([IO.File]::Create($archive), 'Create')
    $path = 'DIR/PROBE.COM'
    try {
        for ($i = 0; $i -lt $Count; $i++) {
            $stream = $zip.CreateEntry($path).Open()
            try { $stream.Write($Data, 0, $Data.Length) } finally { $stream.Dispose() }
        }
    } finally { $zip.Dispose() }
    $stream = [IO.MemoryStream]::new($Data, $false)
    try { $digest = (Get-FileHash -InputStream $stream).Hash } finally { $stream.Dispose() }
    [pscustomobject]@{
        id = 'sample'; format = 'com'
        size = (Get-Item -LiteralPath $archive).Length
        sha256 = (Get-FileHash -LiteralPath $archive).Hash
        files = @([pscustomobject]@{ path = $path; size = $Data.Length; sha256 = $digest })
    }
}

function Assert-RejectedGuest($Sample, [string]$Reason) {
    try { $null = Get-GuestFiles $Sample $folder $false '' }
    catch {
        if ($_.Exception.Message -notlike $Reason) { throw }
        return
    }
    throw "Expected failure matching $Reason"
}

$null = New-Item -ItemType Directory -Path $folder -Force
try {
    $data = [byte[]](0xcd,0x20)
    $sample = New-SampleFixture $data
    $files = Get-GuestFiles $sample $folder $false ''
    if ($files.Count -ne 1 -or ($files['PROBE.COM'] -join ',') -ne '205,32') { throw 'Unexpected selected bytes.' }
    $sample.files[0].size++
    Assert-RejectedGuest $sample 'Unexpected archive directory*'
    $sample.files[0].size--
    $sample.files[0].sha256 = '0' * 64
    Assert-RejectedGuest $sample 'Guest input SHA-256 mismatch*'
    $sample.sha256 = 'f' * 64
    Assert-RejectedGuest $sample 'Guest input SHA-256 mismatch*'
    $sample.size = 2MB + 1
    Assert-RejectedGuest $sample 'Invalid guest size*'
    Assert-RejectedGuest (New-SampleFixture $data 2) 'Unexpected archive directory*'
    $image = [byte[]]::new(128)
    $image[0] = 77; $image[1] = 90; $image[60] = 64; $image[64] = 80; $image[65] = 69
    $sample = New-SampleFixture $image
    Assert-RejectedGuest $sample 'Unexpected COM image*'
    $sample.format = 'mz'
    Assert-RejectedGuest $sample 'Expected a DOS MZ application*'
    $sample.format = 'ne'
    Assert-RejectedGuest $sample 'Expected a 16-bit Windows NE application*'
    $sample.id = 'absent'
    Assert-RejectedGuest $sample 'Missing *-Fetch*'
    Write-Host 'Guest sample checks passed (one selection and nine expected rejections).'
} finally {
    if (Test-Path -LiteralPath $archive) { Remove-Item -LiteralPath $archive }
    [IO.Directory]::Delete($folder, $false)
}
