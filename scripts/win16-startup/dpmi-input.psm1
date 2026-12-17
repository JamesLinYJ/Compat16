# Fixed test vectors contain the ASCII bytes COMPAT16-DPMI-4950.
# The compression formats were produced by Windows bsdtar in raw mode and
# System.IO.Compression.ZipArchive. No guest-supplied file name is used.
function New-DpmiTestInput([string]$Id,[string]$Work) {
    if ($Id -eq 'lua') {
        [IO.File]::WriteAllText((Join-Path $Work 'TEST.LUA'),
            'local s=0 for i=1,99 do s=s+i end io.write("COMPAT16-DPMI-",s)',[Text.Encoding]::ASCII)
        return 'TEST.LUA'
    }
    $extension,$encoded = switch ($Id) {
        bz2   { 'BZ2','QlpoOTFBWSZTWS7CFhIAAASeAAACZyAsIsQAIAAihpgmm9UKYAA6zHIeCVtC0D4u5IpwoSBdhCwk' }
        gzip  { 'GZ','H4sIAL4vImsAA3P29w1wDDE003UJ8PXUNbE0NQAAXRqV1xIAAAA=' }
        lzip  { 'LZ','TFpJUAEXACGTxdKFZ6l8iNDOLgVWJtKt6Q62v4It//oGQABdGpXXEgAAAAAAAAA3AAAAAAAAAA==' }
        unzip { 'ZIP','UEsDBBQAAAAIAAAAIVBdGpXXFAAAABIAAAAIAAAAREFUQS5UWFRz9vcNcAwxNNN1CfD11DWxNDUAAFBLAQIUABQAAAAIAAAAIVBdGpXXFAAAABIAAAAIAAAAAAAAAAAAAAAAAAAAAABEQVRBLlRYVFBLBQYAAAAAAQABADYAAAA6AAAAAAA=' }
        default { throw "Unsupported DPMI input $Id" }
    }
    $leaf = 'DATA.' + $extension
    [IO.File]::WriteAllBytes((Join-Path $Work $leaf),[Convert]::FromBase64String($encoded))
    if ($Id -eq 'unzip') { return '-p',$leaf,'DATA.TXT' }
    return '-dc',$leaf
}
Export-ModuleMember -Function New-DpmiTestInput
