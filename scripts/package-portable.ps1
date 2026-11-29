param(
    [string]$Suffix = "",
    [string]$BinaryName = "",
    [string]$BinaryPath = "",
    [ValidateSet("ai", "no-ai")]
    [string]$Edition = "no-ai",
    [string]$RuntimeManifest = "",
    [string]$OutputDir = "",
    [ValidateSet("none", "zip", "tar.gz")]
    [string]$ArchiveFormat = "none",
    [string]$ArchivePath = "",
    [switch]$Force,
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$projectRoot = [System.IO.Path]::GetFullPath((Split-Path -Parent $PSScriptRoot))
$runtimeRoot = [System.IO.Path]::Combine($projectRoot, "runtime")
$isWindowsHost = $env:OS -eq "Windows_NT"
. (Join-Path $PSScriptRoot "package-edition.ps1")
$editionSuffix = if ($Edition -eq "no-ai") { "" } else { "-ai" }

# Get-FileHash 是 PowerShell 4.0+ 的内置 cmdlet（位于 Microsoft.PowerShell.Utility）。
# 极少数精简过的 Windows 镜像（特别是 LTSC 去掉 PSReadLine + 删了一些内置 cmdlet 的
# 镜像）会缺它；用 .NET 的 SHA256 兜底，输出格式与 `Get-FileHash -Algorithm SHA256`
# 完全一致（小写 64 位十六进制）。PowerShell 5.1 不允许在 `if` 块内用 `function`
# 关键字定义 advanced function（语法解析报错），所以 polyfill 放到独立 .ps1 文件，
# dot-source 进来一次性声明完整函数。
if (-not (Get-Command -Name "Get-FileHash" -CommandType Cmdlet -ErrorAction SilentlyContinue)) {
    . (Join-Path $PSScriptRoot "package-portable.hash-polyfill.ps1")
}

if ([string]::IsNullOrWhiteSpace($Suffix)) {
    $Suffix = if ($isWindowsHost) { "win-x64" } else { "linux-arm64" }
}
if ([string]::IsNullOrWhiteSpace($BinaryName)) {
    $BinaryName = if ($Suffix -eq "win-x64") { "gongwen-assistant.exe" } else { "gongwen-assistant" }
}
if ([string]::IsNullOrWhiteSpace($RuntimeManifest)) {
    $RuntimeManifest = [System.IO.Path]::Combine($runtimeRoot, "SHA256SUMS.$Suffix.txt")
    if (-not (Test-Path -LiteralPath $RuntimeManifest -PathType Leaf)) {
        $RuntimeManifest = [System.IO.Path]::Combine($runtimeRoot, "SHA256SUMS.txt")
    }
}
if ([string]::IsNullOrWhiteSpace($OutputDir)) {
    $OutputDir = [System.IO.Path]::Combine($projectRoot, "dist", "gongwen-assistant$editionSuffix-$Suffix")
}
$RuntimeManifest = [System.IO.Path]::GetFullPath($RuntimeManifest)
$OutputDir = [System.IO.Path]::GetFullPath($OutputDir)

function Test-SamePath([string]$Left, [string]$Right) {
    return [string]::Equals(
        $Left.TrimEnd("\", "/"),
        $Right.TrimEnd("\", "/"),
        [System.StringComparison]::OrdinalIgnoreCase
    )
}

function Assert-DirectoryNotInUse([string]$Path) {
    foreach ($file in Get-ChildItem -LiteralPath $Path -Recurse -File) {
        $stream = $null
        try {
            $stream = [System.IO.File]::Open(
                $file.FullName,
                [System.IO.FileMode]::Open,
                [System.IO.FileAccess]::Read,
                [System.IO.FileShare]::None
            )
        }
        catch {
            throw "Cannot overwrite the portable directory because a file is in use: $($file.FullName). Close the running application and try again."
        }
        finally {
            if ($null -ne $stream) {
                $stream.Dispose()
            }
        }
    }
}

# PDF 由 Typst 在进程内排版。runtime 包（gongwen-runtime v0.7.0 及更早）里还带着
# Tectonic、离线 TeX bundle、旧拼音词库与模型；清单里有也不随包。
function Test-RetiredRuntimeAsset([string]$Relative) {
    $normalized = $Relative.Replace("\", "/")
    return $normalized.StartsWith("tectonic/", [System.StringComparison]::OrdinalIgnoreCase) -or
        $normalized.StartsWith("texbundle/", [System.StringComparison]::OrdinalIgnoreCase) -or
        $normalized.StartsWith("ime/", [System.StringComparison]::OrdinalIgnoreCase) -or
        @("licenses/LICENSE.CTAN", "licenses/LICENSE.TL", "licenses/TECTONIC-LICENSE.txt") -contains $normalized
}

# Overwrite removes the output recursively, so protect drive and project roots.
$protectedPaths = @(
    [System.IO.Path]::GetPathRoot($OutputDir),
    $projectRoot,
    $runtimeRoot,
    [System.IO.Path]::Combine($projectRoot, ".git"),
    [System.IO.Path]::Combine($projectRoot, "src"),
    [System.IO.Path]::Combine($projectRoot, "scripts"),
    [System.IO.Path]::Combine($projectRoot, "font"),
    [System.IO.Path]::Combine($projectRoot, "target")
)
foreach ($protectedPath in $protectedPaths) {
    if (Test-SamePath $OutputDir ([System.IO.Path]::GetFullPath($protectedPath))) {
        throw "Refusing to use a protected directory as portable output: $OutputDir"
    }
}

$overwriteExisting = $false
if (Test-Path -LiteralPath $OutputDir) {
    if (-not (Test-Path -LiteralPath $OutputDir -PathType Container)) {
        throw "Portable output path exists but is not a directory: $OutputDir"
    }

    if ($Force) {
        $overwriteExisting = $true
    }
    else {
        while ($true) {
            $answer = Read-Host "Output directory already exists: $OutputDir`nOverwrite it? [Y/n]"
            switch ($answer.Trim().ToLowerInvariant()) {
                { $_ -in @("", "y", "yes") } {
                    $overwriteExisting = $true
                    break
                }
                { $_ -in @("n", "no") } {
                    Write-Output "Packaging cancelled; existing directory was not changed: $OutputDir"
                    return
                }
                default {
                    Write-Host "Enter Y or N; pressing Enter defaults to Y."
                }
            }
            if ($overwriteExisting) {
                break
            }
        }
    }
}

if (-not (Test-Path -LiteralPath $RuntimeManifest -PathType Leaf)) {
    throw "Missing runtime checksum manifest: $RuntimeManifest"
}

$runtimeEntries = @()
foreach ($line in Get-Content -LiteralPath $RuntimeManifest -Encoding UTF8) {
    $trimmed = $line.Trim()
    if ([string]::IsNullOrWhiteSpace($trimmed) -or $trimmed.StartsWith("#")) {
        continue
    }
    $parts = $trimmed -split "\s+", 2
    if ($parts.Count -ne 2) {
        throw "Invalid checksum line: $line"
    }
    $expected = $parts[0].ToUpperInvariant()
    $relative = $parts[1].Trim().Replace("/", [System.IO.Path]::DirectorySeparatorChar)
    if ((Test-RetiredRuntimeAsset $relative) -or $relative -match "^pi[/\\]") {
        continue
    }
    $asset = [System.IO.Path]::Combine($runtimeRoot, $relative)
    if (-not (Test-Path -LiteralPath $asset -PathType Leaf)) {
        throw "Missing portable runtime asset: $asset"
    }
    $actual = (Get-FileHash -LiteralPath $asset -Algorithm SHA256).Hash.ToUpperInvariant()
    if ($actual -ne $expected) {
        throw "SHA-256 mismatch for $asset`nexpected: $expected`nactual:   $actual"
    }
    $runtimeEntries += [PSCustomObject]@{
        Source = $asset
        Destination = [System.IO.Path]::Combine("runtime", $relative)
    }
}

if (-not $SkipBuild -and -not $BinaryPath) {
    Push-Location $projectRoot
    try {
        if ($Edition -eq "ai") {
            # AI 版不再走默认特性，必须显式加 ai 单独编译。
            cargo build --release --locked --no-default-features --features ai,linux-gtk-dialogs
        }
        else {
            $targetDir = Join-Path $projectRoot "target/no-ai-package"
            cargo build --release --locked --target-dir $targetDir --no-default-features --features task-assistant,linux-gtk-dialogs
            $BinaryPath = Join-Path $targetDir "release/$BinaryName"
        }
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build --release failed with exit code $LASTEXITCODE"
        }
    }
    finally {
        Pop-Location
    }
}

$binarySource = if ($BinaryPath) {
    [System.IO.Path]::GetFullPath($BinaryPath)
} elseif ($Edition -eq "no-ai") {
    $file = if ($Suffix -eq "win-x64") { "gongwen-assistant.exe" } else { "gongwen-assistant" }
    Join-Path $projectRoot "dist/editions/$file"
} else {
    Join-Path $projectRoot "target/release/$BinaryName"
}
if (-not (Test-Path -LiteralPath $binarySource -PathType Leaf)) {
    throw "Built binary not found: $binarySource"
}

Assert-PackageEdition $binarySource $Edition

if ($overwriteExisting) {
    Assert-DirectoryNotInUse $OutputDir
    try {
        Remove-Item -LiteralPath $OutputDir -Recurse -Force
    }
    catch {
        throw "Unable to replace portable output directory: $OutputDir. $($_.Exception.Message)"
    }
}

New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
Copy-Item -LiteralPath $binarySource -Destination (Join-Path $OutputDir $BinaryName)

foreach ($entry in $runtimeEntries) {
    $destination = Join-Path $OutputDir $entry.Destination
    $destinationDirectory = Split-Path -Parent $destination
    New-Item -ItemType Directory -Force -Path $destinationDirectory | Out-Null
    Copy-Item -LiteralPath $entry.Source -Destination $destination
}

# 随包 Pi 运行时：必须已由 scripts/stage-pi-runtime.ps1 组装好，manifest 与当前包
# 平台一致；缺运行时 / 哈希不符 / 不是 npm ci 产物就拒绝出包。
if ($isWindowsHost -and $Suffix -ne "win-x64") {
    throw "Portable suffix $Suffix cannot be built on Windows; Linux runtime must be staged on the target architecture"
}
if (-not $isWindowsHost -and $Suffix -eq "win-x64") {
    throw "Portable suffix win-x64 must be built on Windows"
}
$piPlatform = $Suffix
if ($Edition -eq "ai") {
    $piDir = [System.IO.Path]::Combine($runtimeRoot, "pi")
    $piFiles = & (Join-Path $PSScriptRoot "verify-pi-runtime.ps1") -RuntimeDir $piDir -Platform $piPlatform -ListFiles
    if (-not $piFiles -or $piFiles.Count -eq 0) {
        throw "Pi runtime manifest listed no files: $piDir"
    }
    foreach ($relative in $piFiles) {
        $source = [System.IO.Path]::Combine($piDir, $relative.Replace("/", [System.IO.Path]::DirectorySeparatorChar))
        $destination = [System.IO.Path]::Combine($OutputDir, "runtime", "pi", $relative.Replace("/", [System.IO.Path]::DirectorySeparatorChar))
        $destinationDirectory = Split-Path -Parent $destination
        New-Item -ItemType Directory -Force -Path $destinationDirectory | Out-Null
        Copy-Item -LiteralPath $source -Destination $destination
    }
    # manifest 自己不在文件清单里（它描述清单），必须单独带上，否则启动时校验不过。
    Copy-Item -LiteralPath ([System.IO.Path]::Combine($piDir, "manifest.json")) -Destination ([System.IO.Path]::Combine($OutputDir, "runtime", "pi", "manifest.json")) -Force
    if (-not $isWindowsHost) {
        & chmod 755 ([System.IO.Path]::Combine($OutputDir, "runtime", "pi", "bin", "node"))
        if ($LASTEXITCODE -ne 0) {
            throw "chmod +x failed for the bundled Node"
        }
    }
    if (-not (Test-Path -LiteralPath ([System.IO.Path]::Combine($OutputDir, "runtime", "pi", "manifest.json")) -PathType Leaf)) {
        throw "Pi runtime manifest was not copied into the package"
    }
}

# 初始基础词表独立随包，便于更新：项目自维护的 quan.txt 为唯一正式来源，
# mabiao.txt 只作旧机后备；两者都没有时由使用者在设置页导入。
$baseTableSource = Join-Path $projectRoot "assets/fuma/quan.txt"
if (-not (Test-Path -LiteralPath $baseTableSource -PathType Leaf)) {
    $baseTableSource = Join-Path $projectRoot "assets/fuma/mabiao.txt"
}
if (Test-Path -LiteralPath $baseTableSource -PathType Leaf) {
    $baseTableDir = Join-Path $OutputDir "runtime/ime"
    New-Item -ItemType Directory -Force -Path $baseTableDir | Out-Null
    Copy-Item -LiteralPath $baseTableSource -Destination (Join-Path $baseTableDir "base.txt")
}

# 应用依赖的许可证由本仓库维护；外部 runtime 清单可能尚未包含它。
$matcherLicenseDir = Join-Path $OutputDir "runtime/licenses"
New-Item -ItemType Directory -Force -Path $matcherLicenseDir | Out-Null
Copy-Item -LiteralPath ([System.IO.Path]::Combine($runtimeRoot, "licenses/NUCLEO-MPL-2.0.txt")) -Destination $matcherLicenseDir

Copy-Item -LiteralPath ([System.IO.Path]::Combine($projectRoot, "README.md")) -Destination $OutputDir
Copy-Item -LiteralPath ([System.IO.Path]::Combine($projectRoot, "THIRD_PARTY_NOTICES.md")) -Destination $OutputDir
Copy-Item -LiteralPath ([System.IO.Path]::Combine($projectRoot, "LICENSE")) -Destination $OutputDir
# 稿件包 .gwx 的文档图标：安装包在注册表里登记它（gongwen-assistant.iss 的 [Registry]）。
Copy-Item -LiteralPath ([System.IO.Path]::Combine($projectRoot, "assets/doc-icon/gwx-document.ico")) -Destination $OutputDir
# AI 技能包：把 skills/gongwen-markdown/ 打成 skills/gongwen-markdown.skill 随包分发。
# .skill 就是 zip，顶层一个 gongwen-markdown/ 文件夹。条目名手工拼成正斜杠——
# Compress-Archive 在 PowerShell 5.1 上会写反斜杠，别的工具解压会得到一个怪文件名。
# 程序里的「导出 AI 技能包」按钮用的是编进二进制的同一套文件（src/skill_pack.rs）。
if ($Edition -eq "ai") {
    Copy-Item -LiteralPath ([System.IO.Path]::Combine($projectRoot, "config.example.json")) -Destination $OutputDir
    $skillName = "gongwen-markdown"
    $skillSource = [System.IO.Path]::Combine($projectRoot, "skills", $skillName)
    if (-not (Test-Path -LiteralPath (Join-Path $skillSource "SKILL.md") -PathType Leaf)) {
        throw "Skill source not found: $skillSource"
    }
    $skillOutputDir = Join-Path $OutputDir "skills"
    New-Item -ItemType Directory -Force -Path $skillOutputDir | Out-Null
    $skillArchive = Join-Path $skillOutputDir "$skillName.skill"
    if (Test-Path -LiteralPath $skillArchive) {
        Remove-Item -LiteralPath $skillArchive -Force
    }
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $skillZip = [System.IO.Compression.ZipFile]::Open($skillArchive, [System.IO.Compression.ZipArchiveMode]::Create)
    try {
        $skillPrefix = $skillSource.TrimEnd("\", "/").Length + 1
        foreach ($file in Get-ChildItem -LiteralPath $skillSource -Recurse -File | Where-Object { $_.FullName -notmatch "__pycache__" } | Sort-Object FullName) {
            $entryName = "$skillName/" + $file.FullName.Substring($skillPrefix).Replace("\", "/")
            [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($skillZip, $file.FullName, $entryName, [System.IO.Compression.CompressionLevel]::Optimal) | Out-Null
        }
    }
    finally {
        $skillZip.Dispose()
    }
}

if (-not $isWindowsHost) {
    foreach ($executable in @($BinaryName)) {
        $executablePath = Join-Path $OutputDir $executable
        if (Test-Path -LiteralPath $executablePath) {
            & chmod +x $executablePath
            if ($LASTEXITCODE -ne 0) {
                throw "chmod +x failed: $executablePath"
            }
        }
    }
}

if ($Edition -eq "no-ai") { Assert-NoAiResources $OutputDir }

$outputPrefix = $OutputDir.TrimEnd([System.IO.Path]::DirectorySeparatorChar, [System.IO.Path]::AltDirectorySeparatorChar) + [System.IO.Path]::DirectorySeparatorChar
$manifest = Get-ChildItem -LiteralPath $OutputDir -Recurse -File |
    Sort-Object FullName |
    ForEach-Object {
        $hash = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash
        $relative = $_.FullName.Substring($outputPrefix.Length).Replace("\", "/")
        "$hash  $relative"
    }
$manifest | Set-Content -LiteralPath (Join-Path $OutputDir "SHA256SUMS.txt") -Encoding UTF8

if ($ArchiveFormat -ne "none") {
    if ([string]::IsNullOrWhiteSpace($ArchivePath)) {
        $extension = if ($ArchiveFormat -eq "tar.gz") { "tar.gz" } else { "zip" }
        $ArchivePath = "$OutputDir.$extension"
    }
    $ArchivePath = [System.IO.Path]::GetFullPath($ArchivePath)
    $archiveDirectory = Split-Path -Parent $ArchivePath
    New-Item -ItemType Directory -Force -Path $archiveDirectory | Out-Null
    if (Test-Path -LiteralPath $ArchivePath) {
        Remove-Item -LiteralPath $ArchivePath -Force
    }
    if ($ArchiveFormat -eq "zip") {
        Compress-Archive -Path (Join-Path $OutputDir "*") -DestinationPath $ArchivePath -CompressionLevel Optimal
        if (-not (Test-Path -LiteralPath $ArchivePath -PathType Leaf)) {
            throw "Compress-Archive did not create: $ArchivePath"
        }
    }
    else {
        Push-Location $OutputDir
        try {
            & tar -czf $ArchivePath .
            if ($LASTEXITCODE -ne 0) {
                throw "tar -czf failed with exit code $LASTEXITCODE"
            }
        }
        finally {
            Pop-Location
        }
    }
    Write-Output "Portable archive created: $ArchivePath"
}
else {
    Write-Output "Portable package created: $OutputDir"
}
