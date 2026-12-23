# Cogneva 元启动入口（Windows）。
# 用法（管理员 PowerShell）:
#   iwr -useb https://raw.githubusercontent.com/hcipengm/cogneva/main/bootstrap.ps1 | iex
# K3s 不能原生运行于 Windows，本脚本自动准备 WSL2 + Ubuntu 作为 Linux 运行层，
# 然后在 WSL 内执行与 Linux/macOS 完全相同的一键命令。所有依赖装在 WSL 内，宿主零侵入。
#Requires -RunAsAdministrator
[CmdletBinding()]
param(
    # 强制走/不走国内镜像；缺省自动探测（探 rustup 分发域，不通即国内）
    [ValidateSet('auto', '1', '0')]
    [string]$CnMirror = 'auto'
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Write-Step([string]$Msg) { Write-Host "[bootstrap] $Msg" }

# Gitee's raw face answers 451 for bootstrap.sh itself, so the fallback leg
# reads the same bytes from Gitee's API contents endpoint instead. Doubled
# single quotes are PowerShell's escape inside a single-quoted string; the
# command is handed to sh verbatim, so the inner quoting must survive.
# 与 README / bootstrap.sh 逐字同一条入口命令；CN 模式 Gitee 优先。
# 它把脚本取进变量、验非空再喂 sh：`(A || B) | sh` 在两条腿都失败时把空输入递给
# sh，sh 读空 stdin 以 0 退出，于是下面的 exit code 检查会把它读成「完成」。
$EntryCmdIntl = 'src="$(curl -fsSL -m 15 https://raw.githubusercontent.com/hcipengm/cogneva/main/bootstrap.sh)" || src=""; [ -n "$src" ] || { src="$(curl -fsSL -m 15 ''https://gitee.com/api/v5/repos/hcipengm/cogneva/contents/bootstrap.sh?ref=main'' | sed -n ''s/.*"content":"\([^"]*\)".*/\1/p'' | base64 -d)" || src=""; }; export COGNEVA_CN_MIRROR="${COGNEVA_CN_MIRROR-}"; if [ -n "$src" ]; then printf "%s\n" "$src" | sh; else echo "bootstrap: 入口脚本取不到（两个镜像都不可达，网络受限或镜像故障）；未做任何改动 / could not fetch the entry script, nothing was changed" >&2; false; fi'
$EntryCmdCn   = 'src="$(curl -fsSL -m 15 ''https://gitee.com/api/v5/repos/hcipengm/cogneva/contents/bootstrap.sh?ref=main'' | sed -n ''s/.*"content":"\([^"]*\)".*/\1/p'' | base64 -d)" || src=""; [ -n "$src" ] || { src="$(curl -fsSL -m 15 https://raw.githubusercontent.com/hcipengm/cogneva/main/bootstrap.sh)" || src=""; }; export COGNEVA_CN_MIRROR="${COGNEVA_CN_MIRROR-}"; if [ -n "$src" ]; then printf "%s\n" "$src" | sh; else echo "bootstrap: 入口脚本取不到（两个镜像都不可达，网络受限或镜像故障）；未做任何改动 / could not fetch the entry script, nothing was changed" >&2; false; fi'

function Resolve-CnMirror {
    if ($script:CnMirror -eq '1') { return '1' }
    if ($script:CnMirror -eq '0') { return '0' }
    try {
        Invoke-WebRequest -Uri 'https://static.rust-lang.org/rustup/release-stable.toml' `
            -Method Head -TimeoutSec 5 -UseBasicParsing | Out-Null
        return '0'
    }
    catch {
        Write-Step '检测到受限网络（rustup 分发域不可达），启用国内镜像...'
        return '1'
    }
}

function Test-WslInstalled {
    # wsl --status 在未安装/未启用时会抛错或非零退出
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    wsl.exe --status 2>$null | Out-Null
    $ok = ($LASTEXITCODE -eq 0)
    $ErrorActionPreference = $prev
    return $ok
}

function Ensure-Wsl {
    if (Test-WslInstalled) {
        Write-Step 'WSL 已启用'
        return
    }
    Write-Step '安装 WSL2 + Ubuntu（wsl --install -d Ubuntu）...'
    wsl.exe --install -d Ubuntu
    # wsl --install 在需要重启时返回 3010 或打印重启提示
    if ($LASTEXITCODE -eq 3010) {
        Write-Host ''
        Write-Host '[bootstrap] WSL 组件已安装，需要重启 Windows 后生效。' -ForegroundColor Yellow
        Write-Host '[bootstrap] 重启后请重新运行本脚本（幂等，会自动继续）。' -ForegroundColor Yellow
        exit 0
    }
    if ($LASTEXITCODE -ne 0) {
        # 部分版本已成功但返回非零；复查一次
        if (-not (Test-WslInstalled)) {
            throw "wsl --install 失败（exit $LASTEXITCODE）。请手动运行: wsl --install -d Ubuntu"
        }
    }
    Write-Host ''
    Write-Host '[bootstrap] WSL 已安装。若系统提示需要重启，请重启后重新运行本脚本。' -ForegroundColor Yellow
}

function Test-UbuntuReady {
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    wsl.exe -d Ubuntu -u root -- sh -c 'true' 2>$null | Out-Null
    $ok = ($LASTEXITCODE -eq 0)
    $ErrorActionPreference = $prev
    return $ok
}

function Ensure-Ubuntu {
    if (Test-UbuntuReady) {
        Write-Step 'Ubuntu 发行版可用'
        return
    }
    Write-Step '等待 Ubuntu 初始化（首次启动可能触发交互式建用户，本脚本以 root 运行可跳过）...'
    wsl.exe --install -d Ubuntu --no-launch 2>$null | Out-Null
    $deadline = (Get-Date).AddMinutes(3)
    while ((Get-Date) -lt $deadline) {
        if (Test-UbuntuReady) { return }
        Start-Sleep -Seconds 5
    }
    throw 'Ubuntu 初始化超时。请手动运行一次 "wsl -d Ubuntu" 完成初始化后重跑本脚本。'
}

function Get-BootstrapAptMirrorCandidates {
    # apt 镜像候选表由元启动 bootstrap.sh 给出（单一真源）；WSL 裸机还没有 curl，
    # 只从它那里取候选表，探测由 PowerShell 做。
    $urls = @(
        'https://gitee.com/api/v5/repos/hcipengm/cogneva/contents/bootstrap.sh?ref=main',
        'https://raw.githubusercontent.com/hcipengm/cogneva/main/bootstrap.sh'
    )
    $content = $null
    foreach ($u in $urls) {
        try {
            $resp = Invoke-WebRequest -Uri $u -TimeoutSec 15 -UseBasicParsing
            if ($u -like '*gitee.com*') {
                $json = $resp.Content | ConvertFrom-Json
                if ($json.content) {
                    $clean = $json.content -replace '\s', ''
                    $content = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($clean))
                }
            } elseif ($resp.Content) {
                $content = $resp.Content
            }
            if ($content) { break }
        } catch {
            Write-Host "[bootstrap] bootstrap.sh 源不可达，换下一个: $u"
        }
    }
    if (-not $content) { throw '取不到 bootstrap.sh 的 apt 镜像候选表' }
    $b64 = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($content))
    $out = $b64 | wsl.exe -d Ubuntu -u root -- sh -c 'base64 -d > /tmp/cogneva-bootstrap.sh && (COGNEVA_BOOTSTRAP_SOURCE_ONLY=1 . /tmp/cogneva-bootstrap.sh >/dev/null 2>&1; meta_bootstrap_apt_mirror_candidates)'
    if ($LASTEXITCODE -ne 0) { throw '在 WSL 内调用元启动的 apt 镜像候选表失败' }
    $hosts = @()
    foreach ($line in ($out -split "`r?`n")) {
        $h = $line.Trim()
        if ($h -ne '') { $hosts += ($h -replace '^https?://', '') }
    }
    if ($hosts.Count -eq 0) { throw '元启动没有给出 apt 镜像候选' }
    return $hosts
}

function Set-UbuntuCnApt {
    Write-Step '国内模式：Ubuntu 内换国内 apt 源（候选由元启动给出，按下载速度选最快）...'
    $hosts = Get-BootstrapAptMirrorCandidates
    $aptHost = $null
    $bestMs = [double]::MaxValue
    foreach ($h in $hosts) {
        $sw = [Diagnostics.Stopwatch]::StartNew()
        try {
            Invoke-WebRequest -Uri "https://$h/ubuntu/dists/noble/Release" -TimeoutSec 5 -UseBasicParsing -OutFile $null | Out-Null
            $sw.Stop()
            $ms = $sw.Elapsed.TotalMilliseconds
            Write-Host "[bootstrap] apt 镜像测速 ${h}: $($ms)ms"
            if ($ms -lt $bestMs) { $bestMs = $ms; $aptHost = $h }
        } catch { Write-Host "[bootstrap] apt 镜像不可达，换下一个: $h" }
    }
    if (-not $aptHost) { throw '没有任何 apt 镜像候选可达' }
    Write-Host "[bootstrap] apt 镜像: $aptHost"
    $sed = "sed -i 's|http://archive.ubuntu.com/ubuntu|https://$aptHost/ubuntu|g; s|http://security.ubuntu.com/ubuntu|https://$aptHost/ubuntu|g' /etc/apt/sources.list; if [ -f /etc/apt/sources.list.d/ubuntu.sources ]; then sed -i 's|http://archive.ubuntu.com/ubuntu|https://$aptHost/ubuntu|g; s|http://security.ubuntu.com/ubuntu|https://$aptHost/ubuntu|g' /etc/apt/sources.list.d/ubuntu.sources; fi"
    wsl.exe -d Ubuntu -u root -- sh -c "$sed; apt-get update -qq; apt-get install -y curl ca-certificates"
    if ($LASTEXITCODE -ne 0) { throw 'Ubuntu 内 apt 换源/装 curl 失败' }
}

$cn = Resolve-CnMirror
Ensure-Wsl
Ensure-Ubuntu
if ($cn -eq '1') { Set-UbuntuCnApt }

$entry = if ($cn -eq '1') { $EntryCmdCn } else { $EntryCmdIntl }
Write-Step "在 WSL Ubuntu 内执行与 Linux 完全相同的一键命令，COGNEVA_CN_MIRROR=$cn 已透传..."
# Hand the command to sh over stdin rather than argv. wsl.exe rebuilds a
# Windows command line for the Linux side, and the entry command now carries
# quote characters that a PowerShell-to-native-exe round trip would have to
# quote and escape correctly -- untestable from here, and silently wrong when
# it is. stdin has no such layer: what is written is what sh reads.
# 强制模式用 export 单独一行：入口命令现在是变量赋值开头，写在它前面的
# `VAR=…` 前缀不再落在管道上，不会传给真正的引导器（export 才会）。
"export COGNEVA_CN_MIRROR=$cn`n$entry" | wsl.exe -d Ubuntu -u root -- sh
if ($LASTEXITCODE -ne 0) { throw "WSL 内引导失败（exit $LASTEXITCODE）" }

Write-Host ''
Write-Host '[bootstrap] 完成！Cogneva 已在 WSL Ubuntu 内运行。' -ForegroundColor Green
Write-Host 'WSL2 默认开启 localhostForwarding，浏览器直接访问: http://localhost:8080'
Write-Host '常用命令: wsl -d Ubuntu（进 Linux 层）| wsl --shutdown（停止）'
Start-Process 'http://localhost:8080'
