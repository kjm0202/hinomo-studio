[CmdletBinding()]
param(
    [string]$Version,
    [string]$OutputDir = 'dist/release',
    [string]$SigningKeyPath = $env:HINOMO_SIGNING_KEY_PATH,
    [switch]$SkipFrontendBuild
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$desktop = Join-Path $root 'apps/desktop'
$exeName = 'hinomo-desktop.exe'
$managed = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'portable-files.txt')
$documents = @($managed -cnotmatch '^engines/')
$engineFiles = @($managed -cmatch '^engines/')
$excluded = '(?i)(^|/)(__pycache__|\.venv)(/|$)|\.(pyc|pdb|ckpt|safetensors|gguf|pth|pt|onnx|engine)$|^engines/sdk/test_(watermark_detect|cli_progress)\.py$'

function Assert-ExitCode([string]$command) {
    if ($LASTEXITCODE -ne 0) {
        throw "$command failed (exit $LASTEXITCODE)"
    }
}

function Assert-NoPaths([string]$file) {
    $bytes = [IO.File]::ReadAllBytes($file)
    $patterns = @('[a-z]:[\\/]Users[\\/]', '/home/')
    foreach ($dir in @($root, $repository)) {
        $patterns += [regex]::Escape($dir) -replace '\\\\', '[\\/]'
    }
    $profileName = [IO.Path]::GetFileName($env:USERPROFILE.TrimEnd('\', '/'))
    foreach ($account in @($env:USERNAME, $profileName)) {
        if ($account) { $patterns += [regex]::Escape($account) }
    }
    $pattern = $patterns -join '|'
    $ascii = [Text.Encoding]::GetEncoding(28591).GetString($bytes)
    $asciiCount = [regex]::Matches($ascii, $pattern, 'IgnoreCase').Count
    $wideCount = 0
    foreach ($offset in 0, 1) {
        $wide = [Text.Encoding]::Unicode.GetString($bytes, $offset, $bytes.Length - $offset)
        $wideCount += [regex]::Matches($wide, $pattern, 'IgnoreCase').Count
    }
    Write-Host "Path scan $file ASCII=$asciiCount UTF-16LE=$wideCount"
    if ($asciiCount + $wideCount -ne 0) { throw 'Local paths or account names found in executable' }
}

function Assert-FileList([string[]]$paths, [string[]]$required) {
    if ($paths -match $excluded) { throw 'Excluded files in package' }
    foreach ($path in $paths) {
        if ($path -cnotin $required) { throw "Unexpected file: $path" }
    }
    foreach ($path in $required) {
        if ($path -cnotin $paths) { throw "Missing $path" }
    }
    if ($paths.Count -ne $required.Count) { throw 'Unexpected file count' }
}

function Assert-Package([string]$folder) {
    $files = @(Get-ChildItem -LiteralPath $folder -Recurse -Force -File)
    $paths = @($files | ForEach-Object {
        $_.FullName.Substring($folder.Length + 1).Replace('\', '/')
    })
    Assert-FileList $paths (@($exeName) + $documents + $engineFiles)
    if ($files.Count -ne 35) { throw 'Expected 35 files' }
    Write-Host "Package: $($files.Count) files, 11 engines, 0 excluded"
    Assert-NoPaths (Join-Path $folder $exeName)
}

function Build-Release {
    $oldFlags = $env:RUSTFLAGS
    $oldEncoded = $env:CARGO_ENCODED_RUSTFLAGS
    $oldTarget = $env:CARGO_TARGET_DIR
    try {
        $env:CARGO_TARGET_DIR = Join-Path $root 'target'
        $flags = @('-Clink-arg=/PDBALTPATH:%_PDB%')
        $prefixes = @($root, $repository, $env:CARGO_HOME, $env:RUSTUP_HOME, $env:USERPROFILE, $env:TEMP)
        foreach ($prefix in $prefixes) {
            if (!$prefix) { continue }
            $path = [IO.Path]::GetFullPath($prefix).TrimEnd('\')
            $flags += "--remap-path-prefix=$path=/build"
            $flags += "--remap-path-prefix=$($path.Replace('\', '/'))=/build"
        }
        $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
        $env:RUSTFLAGS = $null
        cargo build -p hinomo-desktop --release --locked --features custom-protocol
        Assert-ExitCode 'cargo build'
    } finally {
        $env:RUSTFLAGS = $oldFlags
        $env:CARGO_ENCODED_RUSTFLAGS = $oldEncoded
        $env:CARGO_TARGET_DIR = $oldTarget
    }
}

Push-Location -LiteralPath $root
try {
    $theme = Join-Path $desktop 'astryx-themes.ts'
    if ([IO.File]::ReadAllBytes($theme) -contains 13) { throw 'astryx-themes.ts must use LF' }
    if ($Version -and $SigningKeyPath) { throw 'Signed packages use the workspace version' }
    if (!$Version) {
        $manifest = [IO.File]::ReadAllText((Join-Path $root 'Cargo.toml'))
        $section = [regex]::Match($manifest, '(?ms)^\[workspace\.package\]\s*(.*?)(?=^\[|\z)')
        $Version = [regex]::Match($section.Groups[1].Value, '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
    }
    if ($Version -notmatch '\A\d+\.\d+\.\d+(?:-[a-zA-Z0-9.-]+)?\z') { throw 'Invalid version' }
    $name = "HinomoStudio-v$Version-windows-x64-portable"
    $common = git rev-parse --path-format=absolute --git-common-dir
    Assert-ExitCode 'git rev-parse'
    $repository = [IO.Directory]::GetParent($common).FullName
    $tracked = git ls-files engines
    Assert-ExitCode 'git ls-files'
    # Apple-only helpers and dependency locks live beside the shared Windows adapters.
    $trackedEngines = @($tracked | Where-Object {
        $_ -cnotmatch '^engines/sdk/((test_)?apple_[a-z0-9_]+|test_watermark_detect|test_cli_progress)\.py$' -and
        $_ -cnotmatch '^engines/mosaic-lada-basicvsrpp/' -and
        $_ -cnotmatch '^engines/[^/]+/macos-arm64/(pyproject\.toml|uv\.lock|weights\.json|[^/]+\.py)$'
    })
    Assert-FileList $trackedEngines $engineFiles
    Push-Location -LiteralPath $desktop
    try {
        if (!$SkipFrontendBuild) {
            npm.cmd run build
            Assert-ExitCode 'npm build'
        }
        if (!(Test-Path -LiteralPath 'dist' -PathType Container)) { throw 'Missing frontend dist' }
        $doctor = npx.cmd astryx doctor --built dist
        $doctor | Write-Host
        Assert-ExitCode 'astryx doctor'
        if (($doctor -join ' ') -notmatch '\bfail:\s*0\b|\b0\s+fail\b') {
            throw 'Expected 0 fail from Astryx'
        }
    } finally { Pop-Location }
    Build-Release
    $exe = Join-Path $root "target/release/$exeName"
    Assert-NoPaths $exe
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $outputPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDir)
    $output = [IO.Directory]::CreateDirectory($outputPath).FullName
    $zip = Join-Path $output "$name.zip"
    $temp = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
    $stage = Join-Path $temp $name
    $unpack = Join-Path $temp 'verify'
    try {
        [IO.Directory]::CreateDirectory($stage) | Out-Null
        [IO.File]::Copy($exe, (Join-Path $stage $exeName))
        foreach ($path in $documents + $engineFiles) {
            $destination = Join-Path $stage $path
            [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($destination)) | Out-Null
            [IO.File]::Copy((Join-Path $root $path), $destination)
        }
        Assert-Package $stage
        $archive = Join-Path $temp "$name.zip"
        # Windows PowerShell's CreateFromDirectory can emit backslashes in ZIP names.
        $stream = [IO.Compression.ZipFile]::Open($archive, 'Create')
        try {
            foreach ($path in @($exeName) + $managed) {
                [IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                    $stream, (Join-Path $stage $path), "$name/$path", 'Optimal') | Out-Null
            }
        } finally { $stream.Dispose() }
        $hash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
        $checksum = "$hash  $name.zip"
        [IO.File]::WriteAllLines("$archive.sha256", [string[]]@($checksum), [Text.Encoding]::ASCII)
        [IO.Compression.ZipFile]::ExtractToDirectory($archive, $unpack)
        Assert-Package (Join-Path $unpack $name)
        if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne $hash -or
            [IO.File]::ReadAllText("$archive.sha256").TrimEnd() -cne $checksum) {
            throw 'SHA-256 verification failed'
        }
        if ($SigningKeyPath) {
            node (Join-Path $PSScriptRoot 'sign-update.mjs') $SigningKeyPath $Version $archive (Join-Path $unpack $name)
            Assert-ExitCode 'sign and verify manifest'
            foreach ($file in 'update-manifest.json', 'update-manifest.json.sig') {
                [IO.File]::Copy((Join-Path $temp $file), (Join-Path $output $file), $true)
            }
        }
        [IO.File]::Copy($archive, $zip, $true)
        [IO.File]::Copy("$archive.sha256", "$zip.sha256", $true)
        Write-Host "Verified $zip ($((Get-Item -LiteralPath $zip).Length) bytes)"
        Write-Host $checksum
    } finally {
        if ([IO.Directory]::Exists($temp)) { [IO.Directory]::Delete($temp, $true) }
    }
} finally {
    Pop-Location
}
