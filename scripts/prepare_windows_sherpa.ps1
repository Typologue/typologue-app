[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $SourceDirectory,
    [Parameter(Mandatory)] [string] $DestinationDirectory,
    [string] $MtExe
)

$ErrorActionPreference = 'Stop'

$source = Get-Item -LiteralPath $SourceDirectory
if (-not $source.PSIsContainer) {
    throw 'SourceDirectory must be the extracted Sherpa-ONNX Windows x64 shared release directory.'
}
$executable = Join-Path $source.FullName 'bin/sherpa-onnx-offline-tts.exe'
$onnxRuntime = Join-Path $source.FullName 'bin/onnxruntime.dll'
if (-not (Test-Path -LiteralPath $executable -PathType Leaf) -or
    -not (Test-Path -LiteralPath $onnxRuntime -PathType Leaf)) {
    throw 'SourceDirectory must contain bin/sherpa-onnx-offline-tts.exe and its adjacent onnxruntime.dll.'
}
$stockHash = 'bf30a06b1210db87287c56b7de4b8eeaa58443c2d5c025ac1a867a2608ca239a'
if ((Get-FileHash -LiteralPath $executable -Algorithm SHA256).Hash -ne $stockHash) {
    throw 'Use the unmodified sherpa-onnx-v1.12.20-win-x64-shared release.'
}

if ($MtExe) {
    $mt = (Get-Item -LiteralPath $MtExe).FullName
} else {
    $mt = (Get-Command mt.exe -CommandType Application -ErrorAction SilentlyContinue).Path
    if (-not $mt) {
        throw 'Run from a Windows SDK developer shell or pass -MtExe with the path to mt.exe.'
    }
}

$separators = [char[]] @([IO.Path]::DirectorySeparatorChar, [IO.Path]::AltDirectorySeparatorChar)
$destination = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($DestinationDirectory)
$destination = $destination.TrimEnd($separators)
$sourcePrefix = $source.FullName.TrimEnd($separators) + [IO.Path]::DirectorySeparatorChar
if ($destination.StartsWith($sourcePrefix, [StringComparison]::OrdinalIgnoreCase)) {
    throw 'DestinationDirectory must be outside SourceDirectory.'
}
if (Test-Path -LiteralPath $destination) {
    throw 'DestinationDirectory already exists. Choose a new directory for the prepared release.'
}

$destinationParent = [IO.Path]::GetDirectoryName($destination)
[void] [IO.Directory]::CreateDirectory($destinationParent)
$staging = Join-Path $destinationParent ('.typologue-sherpa-' + [Guid]::NewGuid().ToString('N'))
try {
    Copy-Item -LiteralPath $source.FullName -Destination $staging -Recurse
    $prepared = Join-Path $staging 'bin/sherpa-onnx-offline-tts.exe'
    $manifest = Join-Path $PSScriptRoot 'windows_sherpa_utf8.manifest'
    & $mt -nologo -manifest $manifest "-outputresource:$prepared;#1"
    if ($LASTEXITCODE -ne 0) {
        throw "Windows SDK mt.exe failed with exit code $LASTEXITCODE."
    }
    [IO.Directory]::Move($staging, $destination)
} finally {
    if (Test-Path -LiteralPath $staging) {
        Remove-Item -LiteralPath $staging -Recurse -Force
    }
}

Write-Output (Join-Path $destination 'bin/sherpa-onnx-offline-tts.exe')
