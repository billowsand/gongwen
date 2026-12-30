# package 技能入口（Windows）：自动识别本机，打包并打开安装程序。
#
# 用法:
#   powershell.exe -ExecutionPolicy Bypass -NoProfile -File .agents\skills\package\scripts\package-local.ps1 <no-ai|ai|all> [-NoInstall] [-SkipBuild]
#
#   no-ai         只打包非 AI 版「公文助手」
#   ai            只打包 AI 版「公文助手 AI 版」
#   all           先 no-ai 后 ai，两版都打包
#   -NoInstall    只打包，不打开安装程序
#   -SkipBuild    复用已编译的二进制，只重打包
#
# 产物由 scripts/package-dev.ps1 生成：版本号为 Cargo.toml 当前版本的下一个补丁号
# 加 -dev（例如 0.10.28 → 0.10.29-dev），安装程序放在 dist\ 下。
# 安装必须由用户手动完成：脚本依次打开安装程序并等待向导关闭，再尝试核对默认安装目录。
param(
    [Parameter(Position = 0)]
    [ValidateSet("no-ai", "ai", "all")]
    [string]$Edition = "no-ai",
    [switch]$NoInstall,
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

$scriptDir = $PSScriptRoot
$projectRoot = [System.IO.Path]::GetFullPath((Join-Path $scriptDir "..\..\..\.."))
Set-Location -LiteralPath $projectRoot

# 精简 Windows 镜像可能缺 Get-FileHash，按现有脚本同一份 polyfill 兜底。
if (-not (Get-Command -Name "Get-FileHash" -CommandType Cmdlet -ErrorAction SilentlyContinue)) {
    . (Join-Path $projectRoot "scripts\package-portable.hash-polyfill.ps1")
}

$isWindowsHost = ([System.Environment]::OSVersion.Platform -eq [System.PlatformID]::Win32NT)
if (-not $isWindowsHost) {
    throw "package-local.ps1 只能在 Windows 上运行；Linux / macOS 请用 package-local.sh。"
}

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw "找不到 cargo；请先安装 Rust 稳定工具链。"
}

$manifest = [System.IO.File]::ReadAllText((Join-Path $projectRoot "Cargo.toml"))
$versionMatch = [regex]::Match($manifest, '(?m)^version\s*=\s*"(?<version>\d+\.\d+\.\d+)"')
if (-not $versionMatch.Success) {
    throw "无法从 Cargo.toml 读取版本号。"
}
$parts = $versionMatch.Groups["version"].Value.Split(".")
$devVersion = "{0}.{1}.{2}-dev" -f $parts[0], $parts[1], ([int]$parts[2] + 1)

$runtimeRoot = Join-Path $projectRoot "runtime"
if (-not (Test-Path -LiteralPath (Join-Path $runtimeRoot "SHA256SUMS.txt") -PathType Leaf) -or
    -not (Test-Path -LiteralPath (Join-Path $runtimeRoot "fonts\GWFangSong.ttf") -PathType Leaf)) {
    throw ("缺少随包 runtime 字体或清单（runtime\SHA256SUMS.txt / runtime\fonts\GWFangSong.ttf）。`n" +
        "先下载并解压 gongwen-runtime v0.8.4 的 runtime.zip 到 runtime\：`n" +
        "  Invoke-WebRequest -Uri `"https://github.com/billowsand/gongwen-runtime/releases/download/v0.8.4/runtime.zip`" -OutFile `"$env:TEMP\gongwen-runtime.zip`"`n" +
        "  Expand-Archive -Path `"$env:TEMP\gongwen-runtime.zip`" -DestinationPath runtime -Force")
}

function Ensure-PiRuntime {
    $verifyScript = Join-Path $projectRoot "scripts\verify-pi-runtime.ps1"
    $stageScript = Join-Path $projectRoot "scripts\stage-pi-runtime.ps1"
    $piDir = Join-Path $runtimeRoot "pi"
    try {
        & $verifyScript -RuntimeDir $piDir -Platform "win-x64"
    }
    catch {
        Write-Host "== 现有 Pi 运行时不可用（$($_.Exception.Message)）"
        Write-Host "== 组装 Pi 运行时（win-x64）：scripts\stage-pi-runtime.ps1 -Platform win-x64 -Force"
        & $stageScript -Platform "win-x64" -Force
    }
}

$editions = @()
if ($Edition -eq "all") {
    $editions = @("no-ai", "ai")
}
else {
    $editions = @($Edition)
}

Write-Host "== 环境：Windows · 版本 $devVersion · 选择 $Edition"

$installers = @()
foreach ($ed in $editions) {
    if ($ed -eq "ai") {
        Ensure-PiRuntime
    }

    Write-Host "== [Windows] 打包 $ed（版本 $devVersion）"
    $packageParams = @{
        Edition = $ed
        Version = $devVersion
    }
    if ($SkipBuild) {
        $packageParams.SkipBuild = $true
    }
    & (Join-Path $projectRoot "scripts\package-dev.ps1") @packageParams

    $suffix = if ($ed -eq "no-ai") { "" } else { "-ai" }
    $installer = Join-Path $projectRoot "dist\gongwen-assistant$suffix-$devVersion-win-x64-setup.exe"
    if (-not (Test-Path -LiteralPath $installer -PathType Leaf)) {
        throw "没有找到预期产物：$installer"
    }
    $hash = (Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Host "== 安装包：$installer"
    Write-Host "== SHA-256：$hash"
    $installers += $installer
}

if (-not $NoInstall) {
    foreach ($installer in $installers) {
        Write-Host "== 打开安装程序，请手动完成安装向导：$installer"
        $process = Start-Process -FilePath $installer -PassThru
        $process.WaitForExit()
        if ($process.ExitCode -ne 0) {
            Write-Warning "安装程序退出码为 $($process.ExitCode)；可能取消了安装或安装失败。"
        }
        else {
            Write-Host "== 安装向导已关闭"
        }
    }

    $installDirs = @{
        "no-ai" = Join-Path $env:LOCALAPPDATA "Programs\GongwenAssistantNoAi"
        "ai" = Join-Path $env:LOCALAPPDATA "Programs\GongwenAssistant"
    }
    foreach ($ed in $editions) {
        $binary = Join-Path $installDirs[$ed] "gongwen-assistant.exe"
        if (Test-Path -LiteralPath $binary -PathType Leaf) {
            $actual = (& $binary --build-edition | Out-String).Trim()
            if ($actual -ne $ed) {
                throw "已安装的二进制版本不符：期望 $ed，实际 '$actual'（$binary）"
            }
            Write-Host "== 已安装校验：$binary（edition=$actual）"
        }
        else {
            Write-Host "== 未在默认目录找到已安装程序（可能取消安装或选用了其他目录）：$binary"
        }
    }
}
else {
    Write-Host "== -NoInstall：已生成安装包，未打开安装程序"
}

Write-Host "== 完成：$Edition"
foreach ($installer in $installers) {
    Write-Host "   安装包：$installer"
}
