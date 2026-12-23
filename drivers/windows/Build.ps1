# Build and validate only. Never registers, installs, or loads the driver.
[CmdletBinding()]
param(
    [string] $SdkRoot = (Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Windows Kits\10'),
    [string] $WdkRoot = $SdkRoot,
    [string] $Output = (Join-Path $PSScriptRoot '..\..\dist\controls-x64'),
    [switch] $PrepareSubmission
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$ver = '10.0.26100.0'
$kmdf = '1.27'
$target = 'x86_64-pc-windows-msvc'
$vswhere = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$vs) { throw 'MSVC x64 Build Tools are required.' }
$msvc = Get-Content -LiteralPath (Join-Path $vs 'VC\Auxiliary\Build\Microsoft.VCToolsVersion.default.txt') -Raw
$toolset = Join-Path $vs ('VC\Tools\MSVC\' + $msvc.Trim())
$tools = Join-Path $toolset 'bin\Hostx64\x64'
$kit = (Resolve-Path -LiteralPath $WdkRoot).Path
$sdk = (Resolve-Path -LiteralPath $SdkRoot).Path
$verifier = Join-Path $kit "tools\$ver\x64\InfVerif.exe"
if (!(Test-Path -LiteralPath $verifier)) {
    $verifier = Join-Path $kit "bin\$ver\x64\InfVerif.exe"
}

function Invoke-CheckedTool([string]$File, [string[]]$Arguments) {
    & $File @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$File returned $LASTEXITCODE" }
}

# Each invocation gets a new folder. Never mix a previous signed package
# or untracked files with a new catalog.
$build = New-Item -ItemType Directory -Path (Join-Path $Output ([Guid]::NewGuid().ToString('N'))) -Force
$work = $build.FullName
$package = (New-Item -ItemType Directory -Path (Join-Path $work 'package')).FullName
$symbols = (New-Item -ItemType Directory -Path (Join-Path $work 'symbols')).FullName
$name = 'UnSynapsedControls'
$source = Join-Path $PSScriptRoot 'driver.rs'
Invoke-CheckedTool 'rustc' @('--edition=2024', '--test', '--target', $target, $source, '-o', "$work\policy-tests.exe")
Invoke-CheckedTool "$work\policy-tests.exe" @()
Invoke-CheckedTool 'rustc' @('--edition=2024', '--crate-type', 'lib', '--emit=obj', '--target', $target,
    '-Cpanic=abort', '-Copt-level=3', '-Cjump-tables=no', '-Cdebuginfo=1', $source, '-o', "$work\driver.obj")

$flags = @('/nologo','/c','/W4','/WX','/O2','/Oi','/kernel','/TC','/std:c17','/Zc:preprocessor',
    '/GS','/guard:cf','/Zl','/Z7','/Gy','/sdl','/analyze:quiet','/analyze:external-',
    '/DAMD64','/D_AMD64_','/DWINNT','/D_WIN64','/D_WIN32_WINNT=0x0A00','/DNTDDI_VERSION=0x0a000007',
    '/DDEPRECATE_DDK_FUNCTIONS=1','/DKMDF_VERSION_MAJOR=1','/DKMDF_VERSION_MINOR=27',
    '/external:W0',"/external:I$kit\Include\$ver\km","/external:I$kit\Include\$ver\km\crt",
    "/external:I$kit\Include\wdf\kmdf\$kmdf","/external:I$sdk\Include\$ver\shared",
    "/external:I$toolset\include")
foreach ($unit in @('device','channel')) {
    Invoke-CheckedTool "$tools\cl.exe" ($flags + @("/Fo$work\$unit.obj", "$PSScriptRoot\$unit.c"))
}
Invoke-CheckedTool "$sdk\bin\$ver\x64\rc.exe" @('/nologo',"/fo$work\version.res","$PSScriptRoot\version.rc")
$link = @('/nologo','/WX','/driver:wdm','/kernel','/subsystem:native,10.00',
    '/machine:X64','/entry:FxDriverEntry','/nodefaultlib','/integritycheck','/opt:ref','/opt:icf',
    '/incremental:no','/dynamicbase','/nxcompat','/guard:cf','/release','/align:0x1000',
    '/debug:full','/pdbaltpath:%_PDB%',"/pdb:$work\$name.pdb","/pdbstripped:$symbols\$name.pdb",
    "/out:$package\$name.sys")
$kernel = "$kit\Lib\$ver\km\x64"
$wdf = "$kit\Lib\wdf\kmdf\x64\$kmdf"
$objects = @("$kernel\ntoskrnl.lib","$kernel\hal.lib","$kernel\wmilib.lib",
    "$kernel\bufferoverflowfastfailk.lib","$wdf\wdfldr.lib","$wdf\wdfdriverentry.lib",
    "$work\device.obj","$work\channel.obj","$work\driver.obj","$work\version.res")

if ($PrepareSubmission) {
    # LINK records absolute object and library paths even in a stripped
    # PDB. Stage just those inputs outside the developer's user profile.
    $temp = (Resolve-Path -LiteralPath "$env:SystemRoot\Temp").Path
    $stage = Join-Path $temp ("UnSynapsed-" + [Guid]::NewGuid().ToString('N'))
    $null = New-Item -ItemType Directory -Path $stage
    $inputs = $objects | ForEach-Object { Join-Path $stage ([IO.Path]::GetFileName($_)) }
    try {
        Copy-Item -LiteralPath $objects -Destination $stage
        Invoke-CheckedTool "$tools\link.exe" ($link + $inputs)
    } finally {
        $folder = Get-Item -LiteralPath $stage
        if ($folder.FullName -ne $stage -or $folder.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw 'Unexpected link staging directory.'
        }
        foreach ($file in $inputs) {
            if (Test-Path -LiteralPath $file -PathType Leaf) { Remove-Item -LiteralPath $file }
        }
        [IO.Directory]::Delete($stage, $false)
    }
} else {
    Invoke-CheckedTool "$tools\link.exe" ($link + $objects)
}

$inf = "$package\$name.inf"
[IO.File]::WriteAllLines($inf, [IO.File]::ReadAllLines("$PSScriptRoot\$name.inf"), [Text.Encoding]::ASCII)
Invoke-CheckedTool $verifier @('/h', '/v', $inf)
Invoke-CheckedTool $verifier @('/w', '/v', $inf)
Invoke-CheckedTool "$kit\bin\$ver\x64\ApiValidator.exe" @("-BinaryPath:$package\$name.sys",
    "-SupportedApiXmlFiles:$kit\build\$ver\universalDDIs\x64\UniversalDDIs.xml")
Invoke-CheckedTool "$kit\bin\$ver\x86\Inf2Cat.exe" @("/driver:$package", '/os:10_19H1_X64,10_VB_X64,10_CO_X64,10_NI_X64,10_GE_X64')
Write-Output "Unsigned development package in $package"

if ($PrepareSubmission) {
    # Only public symbols belong in the cabinet, never the full PDB.
    Push-Location -LiteralPath $work
    try {
        $manifest = @(
            '.OPTION EXPLICIT'
            '.Set Cabinet=on'
            '.Set Compress=on'
            '.Set CompressionType=MSZIP'
            '.Set MaxDiskSize=0'
            '.Set DiskDirectoryTemplate=.'
            ".Set CabinetNameTemplate=$name-unsigned.cab"
            ".Set DestinationDir=$name"
            "package\$name.inf"
            "package\$name.sys"
            "package\$name.cat"
            "symbols\$name.pdb"
        )
        [IO.File]::WriteAllLines("$work\package.ddf", $manifest, [Text.Encoding]::ASCII)
        Invoke-CheckedTool "$env:SystemRoot\System32\makecab.exe" @('/F', 'package.ddf')
        if (!(Test-Path -LiteralPath "$work\$name-unsigned.cab" -PathType Leaf)) {
            throw 'No driver cabinet was created.'
        }
        Write-Output "Unsigned submission candidate in $work\$name-unsigned.cab"
    } finally {
        Pop-Location
    }
}
