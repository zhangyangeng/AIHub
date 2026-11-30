# Aihub 开机自启检查器（Windows）。
#
# 目的：把「自启到底对不对」从「重启一次看看」变成几条能立刻跑完的断言。
#
# 为什么不用重启：系统启动项做的事只有一件——在登录时执行 Run 值那条命令行。
# 所以「自启后的行为」用手动跑同一条命令行就能验全：窗口是否藏着、只留托盘、
# 建了几个 webview、占多少内存、唤出键是否能用。逐条手验太累，这里一次跑完。
#
# 只有一条验不了：「登录时系统是否真的执行了它」。那需要一次注销/重启，
# 脚本会在最后把这条单独列出来，其余全部离线可验。
#
# 用法：
#   powershell -ExecutionPolicy Bypass -File tools/autostart-check.ps1
#   powershell -ExecutionPolicy Bypass -File tools/autostart-check.ps1 -Launch
#   powershell -ExecutionPolicy Bypass -File tools/autostart-check.ps1 -Launch -Summon
#   powershell -ExecutionPolicy Bypass -File tools/autostart-check.ps1 -Exe <打包版 exe 路径> -Launch -Summon
#
# 参数：
#   -Launch     用 --autostart 真的拉起一次，验运行态（默认只做静态检查）
#   -Summon     再起一个实例模拟「唤出」（隐含 -Launch），验站点视图有没有补建
#   -Exe        指定要验的 exe；不给就按 Run 值 → 安装目录 → target\{release,debug} 找
#   -WaitSec    拉起后等多久再看（默认 10 秒；站点多、机器慢就调大）
#   -Force      已经有一个实例在跑时，先关掉它（否则测出来的结果会被单实例干扰）
#   -Keep       验完不关自己拉起的进程
#
# 退出码：0 全部通过；1 有 FAIL。

param(
    [string]$Exe = '',
    [switch]$Launch,
    [switch]$Summon,
    [int]$WaitSec = 10,
    [switch]$Force,
    [switch]$Keep
)

$ErrorActionPreference = 'Stop'
if ($Summon) { $Launch = $true }

$AppName = 'Aihub'
$RunKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$ApprovedKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run'
$AutostartFlag = '--autostart'
$MB = 1MB

$script:results = @()

function Add-Result {
    param(
        [ValidateSet('PASS', 'FAIL', 'WARN', 'INFO', 'SKIP')][string]$Level,
        [string]$Name,
        [string]$Detail = ''
    )
    $script:results += [pscustomobject]@{ Level = $Level; Name = $Name; Detail = $Detail }
    $color = 'Gray'
    if ($Level -eq 'PASS') { $color = 'Green' }
    elseif ($Level -eq 'FAIL') { $color = 'Red' }
    elseif ($Level -eq 'WARN') { $color = 'Yellow' }
    elseif ($Level -eq 'INFO') { $color = 'DarkCyan' }
    $tag = $Level.PadRight(4)
    if ($Detail -ne '') {
        Write-Host ("  [{0}] {1} —— {2}" -f $tag, $Name, $Detail) -ForegroundColor $color
    }
    else {
        Write-Host ("  [{0}] {1}" -f $tag, $Name) -ForegroundColor $color
    }
}

function Get-Config {
    # 配置才是「用户的意图」；注册表是「系统里的事实」。两者不一致时以配置为准来报错，
    # 因为 reconcile() 每次启动都会照着配置把注册表补齐。
    $path = Join-Path $env:APPDATA (Join-Path $AppName 'config.json')
    if (-not (Test-Path $path)) { return $null }
    try { return (Get-Content $path -Raw -Encoding UTF8 | ConvertFrom-Json) } catch { return $null }
}

function Get-RunEntry {
    $item = Get-ItemProperty -Path $RunKey -Name $AppName -ErrorAction SilentlyContinue
    if (-not $item) { return $null }
    return [string]$item.$AppName
}

function Get-ApprovalState {
    <#
      任务管理器里点「禁用」不会删 Run 值，而是往 StartupApproved\Run 写一个二进制值：
      首字节 02 / 06 = 允许启动，03 / 07 = 已禁用。只查 Run 键会把「被禁用」误判成正常。
      值不存在 = 从没被禁用过，等同启用（Windows 的默认行为）。
    #>
    $item = Get-ItemProperty -Path $ApprovedKey -Name $AppName -ErrorAction SilentlyContinue
    if (-not $item) { return @{ State = 'Missing'; Byte = -1 } }
    $bytes = $item.$AppName
    if ($bytes -isnot [byte[]] -or $bytes.Length -eq 0) { return @{ State = 'Unknown'; Byte = -1 } }
    $first = [int]$bytes[0]
    $state = 'Unknown'
    if ($first -eq 0x02 -or $first -eq 0x06) { $state = 'Enabled' }
    elseif ($first -eq 0x03 -or $first -eq 0x07) { $state = 'Disabled' }
    return @{ State = $state; Byte = $first; Raw = (($bytes | ForEach-Object { $_.ToString('X2') }) -join ' ') }
}

function Split-CommandLine {
    <#
      Run 值是「一整条命令行」，不是「路径 + 参数」两个字段。路径带空格又没有引号时，
      ShellExecute 会把它切碎，开机会弹「选择打开方式」。所以引号本身是要验的东西。
    #>
    param([string]$Value)

    $m = [regex]::Match($Value, '^\s*"([^"]+)"\s*(.*)$')
    if ($m.Success) {
        return @{ Quoted = $true; Path = $m.Groups[1].Value; Args = $m.Groups[2].Value.Trim() }
    }
    $parts = $Value.Trim() -split '\s+', 2
    $rest = ''
    if ($parts.Count -gt 1) { $rest = $parts[1].Trim() }
    return @{ Quoted = $false; Path = $parts[0]; Args = $rest }
}

function Resolve-AppExe {
    param([string]$FromRunValue)

    if ($Exe -ne '') {
        if (Test-Path $Exe) { return (Resolve-Path $Exe).Path }
        return $null
    }
    if ($FromRunValue -ne '' -and (Test-Path $FromRunValue)) { return (Resolve-Path $FromRunValue).Path }

    $candidates = @(
        (Join-Path $env:LOCALAPPDATA (Join-Path $AppName 'aihub.exe')),
        (Join-Path $PSScriptRoot '..\src-tauri\target\release\aihub.exe'),
        (Join-Path $PSScriptRoot '..\src-tauri\target\debug\aihub.exe')
    )
    foreach ($c in $candidates) {
        if ($c -and (Test-Path $c)) { return (Resolve-Path $c).Path }
    }
    return $null
}

function Get-AppTree {
    # 从宿主进程往下抓整棵树：WebView2 的进程不属于我们按名字找，只能顺着父进程走。
    param([int]$RootPid)

    $all = @{}
    foreach ($p in (Get-CimInstance Win32_Process)) { $all[[int]$p.ProcessId] = $p }

    $out = @()
    $seen = @{}
    $queue = New-Object System.Collections.Queue
    $queue.Enqueue($RootPid)
    while ($queue.Count -gt 0) {
        $cur = [int]$queue.Dequeue()
        if ($seen.ContainsKey($cur)) { continue }
        $seen[$cur] = $true
        $proc = $all[$cur]
        if (-not $proc) { continue }
        $out += $proc
        foreach ($k in @($all.Keys)) {
            if ([int]$all[$k].ParentProcessId -eq $cur) { $queue.Enqueue($k) }
        }
    }
    return $out
}

function Get-TreeStats {
    <#
      私有工作集才是任务管理器「内存」列的口径（mem-probe.ps1 里有完整说明），
      这里只取合计，够对比「静默启动 vs 唤出后」了。
    #>
    param([int]$RootPid)

    $perf = @{}
    foreach ($c in (Get-CimInstance Win32_PerfFormattedData_PerfProc_Process)) {
        $perf[[int]$c.IDProcess] = $c
    }

    $tree = Get-AppTree -RootPid $RootPid
    $private = 0
    foreach ($p in $tree) {
        $procId = [int]$p.ProcessId
        if ($perf.ContainsKey($procId)) { $private += [int64]$perf[$procId].WorkingSetPrivate }
    }
    return @{
        Pids      = @($tree | ForEach-Object { [int]$_.ProcessId })
        Count     = @($tree).Count
        PrivateMB = [math]::Round($private / $MB, 1)
    }
}

function Get-CreatedViews {
    <#
      站点视图建了几个，只能问应用自己。从进程命令行里认不出来：Windows 上所有 webview
      共用 `Local\<identifier>\EBWebView` 一个 WebView2 数据目录（partition_dir 只在
      tauri-runtime-wry 里当 WebContext 的 map key 用，不落到 --user-data-dir 上），
      所以按 `WebViews\<id>` 去捞永远是 0 个，会给出「静默没建视图」的假 PASS。
      relayout 每次新建都会往 stderr 打一行 `[aihub] 新建站点视图: ["deepseek"]`，
      启动时用 -RedirectStandardError 接住它，这句日志就是唯一可靠的信号。
    #>
    param([string]$LogPath)

    if (-not (Test-Path $LogPath)) { return @() }
    $last = Get-Content $LogPath -Encoding UTF8 -ErrorAction SilentlyContinue |
        Where-Object { $_ -match '新建站点视图' } | Select-Object -Last 1
    if (-not $last) { return @() }
    $m = [regex]::Match($last, '\[(.*)\]')
    if (-not $m.Success) { return @() }
    $inner = $m.Groups[1].Value.Trim()
    if ($inner -eq '') { return @() }
    return @($inner -split ',' | ForEach-Object { $_.Trim().Trim('"') })
}

function Get-WindowTitle {
    <#
      「窗口有没有露脸」只能从外面看。Get-Process 的 MainWindowTitle 不可靠：它会挑到
      单实例插件那个 16x16 的隐藏消息窗口（标题是 <identifier>-siw），一直不变。
      tasklist /V 给的是真正的窗口标题：藏着时同样是 -siw 那个，露出来后才是 "Aihub"。
    #>
    param([int]$TargetPid)

    $line = & tasklist /V /FI "PID eq $TargetPid" /FO CSV /NH 2>$null
    if (-not $line) { return '' }
    $parts = $line -split '","'
    return ($parts[-1].Trim('"'))
}

function Find-AutostartProcess {
    # 只认命令行里带 --autostart 的那个，避免把残留实例当成刚拉起的。
    $hits = @()
    foreach ($p in (Get-CimInstance Win32_Process -Filter "Name='aihub.exe'")) {
        $cmd = [string]$p.CommandLine
        if ($cmd -match [regex]::Escape($AutostartFlag)) {
            $hits += [pscustomobject]@{ Pid = [int]$p.ProcessId; CommandLine = $cmd }
        }
    }
    return $hits
}

function Stop-AppTree {
    param([int]$RootPid)
    $tree = Get-AppTree -RootPid $RootPid
    $ids = @($tree | ForEach-Object { [int]$_.ProcessId })
    [array]::Reverse($ids)
    foreach ($procId in $ids) {
        Stop-Process -Id $procId -Force -ErrorAction SilentlyContinue
    }
}

# ---------------------------------------------------------------- 静态检查

Write-Host ''
Write-Host "Aihub 开机自启检查" -ForegroundColor Cyan
Write-Host ("  平台：{0}    PowerShell：{1}" -f [Environment]::OSVersion.VersionString, $PSVersionTable.PSVersion) -ForegroundColor DarkGray
Write-Host ''

if ($env:OS -ne 'Windows_NT') {
    Write-Host '这不是 Windows，Run 键那套检查不适用。' -ForegroundColor Yellow
    exit 1
}

$cfg = Get-Config
$wantOn = $false
if ($cfg -and $cfg.PSObject.Properties['autoStart']) { $wantOn = [bool]$cfg.autoStart }

if ($cfg) {
    $ver = '?'
    if ($cfg.PSObject.Properties['version']) { $ver = $cfg.version }
    Add-Result INFO '配置文件' ("autoStart={0}  configVersion={1}" -f $wantOn, $ver)
}
else {
    Add-Result WARN '配置文件' "读不到 $env:APPDATA\$AppName\config.json（应用还没启动过？）"
}

$runValue = Get-RunEntry
$runPath = ''
if ($null -eq $runValue) {
    if ($wantOn) {
        Add-Result FAIL 'Run 启动项' '配置里开着，注册表里却没有——写失败了，或者装到新目录后还没启动过一次（reconcile 要等应用起来才补）'
    }
    else {
        Add-Result INFO 'Run 启动项' '不存在（自启没开，这是默认状态）'
    }
}
else {
    Add-Result PASS 'Run 启动项' "存在：$runValue"
    $parsed = Split-CommandLine -Value $runValue
    $runPath = $parsed.Path

    if ($parsed.Quoted) {
        Add-Result PASS '路径带引号' '路径用引号包住了，用户名/目录名带空格也不会被切碎'
    }
    else {
        Add-Result FAIL '路径带引号' ("没引号：{0} —— 路径一旦含空格，开机会被切成「C:\Users\Zhang」+ 一串参数，弹「选择打开方式」而不是启动应用" -f $runValue)
    }

    if ($parsed.Args -eq $AutostartFlag) {
        Add-Result PASS '启动参数' $AutostartFlag
    }
    elseif ($parsed.Args -eq '') {
        Add-Result FAIL '启动参数' "缺少 $AutostartFlag —— 应用会当成「用户手动双击」，开机就弹窗口"
    }
    else {
        Add-Result FAIL '启动参数' ("是 [{0}]，应为 [{1}]" -f $parsed.Args, $AutostartFlag)
    }

    if (Test-Path $runPath) {
        Add-Result PASS '启动项指向的 exe 存在' $runPath
    }
    else {
        Add-Result FAIL '启动项指向的 exe 存在' ("指向了不存在的路径：{0}（装到新目录、或卸载后残留；应用下次启动会自己修，一直不修就是写不进去）" -f $runPath)
    }
}

$approval = Get-ApprovalState
switch ($approval.State) {
    'Missing' { Add-Result INFO '系统启动项审批' '没有 StartupApproved 记录 = 从没被禁用过，等同启用' }
    'Enabled' { Add-Result PASS '系统启动项审批' ("已启用（首字节 0x{0:X2}，{1}）" -f $approval.Byte, $approval.Raw) }
    'Disabled' { Add-Result FAIL '系统启动项审批' ("被禁用了（首字节 0x{0:X2}，{1}）—— 任务管理器/系统把它关掉了，Run 键还在也照样不会启动" -f $approval.Byte, $approval.Raw) }
    default { Add-Result WARN '系统启动项审批' ("状态字节不认识：{0}" -f $approval.Raw) }
}

if ($null -ne $runValue -and -not $wantOn) {
    Add-Result WARN '配置与系统一致性' '配置说关着，注册表里却还有启动项 —— 从设置页关掉一次才会被清掉'
}

$appExe = Resolve-AppExe -FromRunValue $runPath
if ($appExe) {
    Add-Result INFO '本次要验的 exe' $appExe
    if ($runPath -ne '' -and (Test-Path $runPath)) {
        $a = (Resolve-Path $runPath).Path
        if ($a -ne $appExe) {
            Add-Result WARN '启动项与本次 exe 不一致' ("启动项指向 {0}，本次验的是 {1}" -f $a, $appExe)
        }
    }
}
else {
    Add-Result WARN '本次要验的 exe' '没找到，运行态检查会跳过；用 -Exe 指定'
}

# ---------------------------------------------------------------- 运行态检查

if (-not $Launch) {
    Add-Result SKIP '运行态检查' '没加 -Launch，跳过（加 -Launch 验窗口是否藏着、站点视图是否没建）'
    if ($Summon) { }
}
elseif (-not $appExe) {
    Add-Result SKIP '运行态检查' '没有可用的 exe'
}
else {
    $running = @(Get-Process -Name 'aihub' -ErrorAction SilentlyContinue)
    if ($running.Count -gt 0) {
        if ($Force) {
            foreach ($r in $running) { Stop-AppTree -RootPid $r.Id }
            Start-Sleep -Milliseconds 1200
            Add-Result INFO '已有实例' '按要求先关掉了'
        }
        else {
            Add-Result SKIP '运行态检查' '已经有一个实例在跑，单实例会接管 --- 加 -Force 让脚本先关掉它'
            $appExe = ''
        }
    }
}

if ($Launch -and $appExe) {
    Write-Host ''
    # PowerShell 5.1 的 Start-Process 带重定向时会重建环境块，而它内部那个字典不区分
    # 大小写：环境里同时存在 HTTPS_PROXY 和 https_proxy 就直接抛「已添加项」，
    # 应用根本拉不起来（现象是脚本报 Start-Process 失败，跟自启无关）。
    # 两份值一样，删掉小写那份即可，子进程照样能读到代理；只动本进程，不改系统。
    foreach ($dup in @('https_proxy', 'http_proxy', 'no_proxy', 'all_proxy')) {
        if (Test-Path "Env:$dup") { Remove-Item "Env:$dup" -ErrorAction SilentlyContinue }
    }

    Write-Host "用 $AutostartFlag 拉起，等 $WaitSec 秒…" -ForegroundColor DarkGray
    # 接住 stderr：站点视图建没建，只有应用自己打的那行日志说得准（见 Get-CreatedViews）
    $errLog = Join-Path $env:TEMP ("aihub-autostart-{0}.log" -f $PID)
    Remove-Item $errLog -ErrorAction SilentlyContinue
    Start-Process -FilePath $appExe -ArgumentList $AutostartFlag -RedirectStandardError $errLog | Out-Null

    $target = $null
    $deadline = (Get-Date).AddSeconds($WaitSec)
    while ((Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 500
        # 一定要 @() 包一层：函数只命中一个进程时返回的是单个对象，
        # PSCustomObject 没有 Count 成员（不是 1，是 $null），直接比大小永远不成立。
        $hits = @(Find-AutostartProcess)
        if ($hits.Count -gt 0) { $target = $hits[0]; break }
    }
    # 进程起来了不代表 webview 都就位了：站点视图要等外壳加载完才建，多给一点余量
    Start-Sleep -Seconds 3

    if (-not $target) {
        Add-Result FAIL '自启进程起来了' "等 $WaitSec 秒没看到带 $AutostartFlag 的 aihub 进程"
    }
    else {
        Add-Result PASS '自启进程起来了' ("pid={0}，命令行 {1}" -f $target.Pid, $target.CommandLine)

        $title = Get-WindowTitle -TargetPid $target.Pid
        if ($title -eq $AppName) {
            Add-Result FAIL '窗口没有露脸' "窗口标题是 [$title]，说明主窗口已经显示 --- 开机时会盖住用户正在用的东西"
        }
        else {
            Add-Result PASS '窗口没有露脸' ("窗口标题是 [{0}]，主窗口没显示" -f $title)
        }

        $stats = Get-TreeStats -RootPid $target.Pid

        # 外壳起没起来，是后面所有站点视图断言的前提。从受限环境（沙箱、作业对象）
        # 启动时 WebView2 建不出渲染进程，应用会卡在建外壳那一步，这时「没建站点
        # 视图」是假象——先把它点出来，别让人照着 FAIL 去查布局代码。
        $logText = ''
        if (Test-Path $errLog) { $logText = Get-Content $errLog -Raw -Encoding UTF8 -ErrorAction SilentlyContinue }
        if ($logText -notmatch '外壳 webview 已创建') {
            Add-Result WARN '外壳 webview' '日志里没有「外壳 webview 已创建」—— 应用可能没起界面（从受限环境启动时常见），下面站点视图的结论不可信，换成自己的终端重跑'
        }

        $views0 = @(Get-CreatedViews -LogPath $errLog)
        if ($views0.Count -eq 0) {
            Add-Result PASS '站点视图没有提前建' ("进程树 {0} 个，私有 {1} MB，没有『新建站点视图』日志" -f $stats.Count, $stats.PrivateMB)
        }
        else {
            Add-Result FAIL '站点视图没有提前建' ("静默启动就建了 {0} 个站点视图（{1}）—— 开机那会儿最不该抢的内存被抢了" -f $views0.Count, ($views0 -join ', '))
        }

        if ($Summon) {
            Write-Host ''
            Write-Host '再起一个实例模拟唤出…' -ForegroundColor DarkGray
            Start-Process -FilePath $appExe | Out-Null
            Start-Sleep -Seconds 4

            $title2 = Get-WindowTitle -TargetPid $target.Pid
            if ($title2 -eq $AppName) {
                Add-Result PASS '唤出后窗口显示' ("窗口标题变成 [{0}]" -f $title2)
            }
            else {
                Add-Result FAIL '唤出后窗口显示' ("窗口标题还是 [{0}]，没唤出来" -f $title2)
            }

            $stats2 = Get-TreeStats -RootPid $target.Pid
            $panes = 0
            if ($cfg -and $cfg.PSObject.Properties['panes']) { $panes = @($cfg.panes).Count }
            $views1 = @(Get-CreatedViews -LogPath $errLog)
            $fresh = @($views1 | Where-Object { $views0 -notcontains $_ })
            if ($fresh.Count -gt 0) {
                Add-Result PASS '唤出后补建了站点视图' ("{0} 个（{1}），私有 {2} MB" -f $fresh.Count, ($fresh -join ', '), $stats2.PrivateMB)
            }
            elseif ($panes -gt 0) {
                Add-Result FAIL '唤出后补建了站点视图' ("配置里有 {0} 栏要显示，但日志里没有新的『新建站点视图』—— 若上面已警告外壳没起来，先解决那个再查布局" -f $panes)
            }
            else {
                Add-Result INFO '唤出后补建了站点视图' '配置里没有要显示的栏，跳过'
            }

            Add-Result INFO '静默 vs 唤出 资源对比' ("进程 {0} → {1}，私有 {2} MB → {3} MB" -f $stats.Count, $stats2.Count, $stats.PrivateMB, $stats2.PrivateMB)
        }

        if (-not $Keep) {
            Stop-AppTree -RootPid $target.Pid
            Start-Sleep -Milliseconds 800
            $left = @(Get-Process -Name 'aihub' -ErrorAction SilentlyContinue)
            if ($left.Count -eq 0) {
                Add-Result PASS '收尾' '已关掉本次拉起的进程'
            }
            else {
                Add-Result WARN '收尾' ("还剩 {0} 个 aihub 进程没关掉" -f $left.Count)
            }
        }
    }
}

# ---------------------------------------------------------------- 汇总

$fail = @($script:results | Where-Object { $_.Level -eq 'FAIL' }).Count
$warn = @($script:results | Where-Object { $_.Level -eq 'WARN' }).Count
$pass = @($script:results | Where-Object { $_.Level -eq 'PASS' }).Count

Write-Host ''
Write-Host ('通过 {0} / 警告 {1} / 失败 {2}' -f $pass, $warn, $fail) -ForegroundColor $(if ($fail -gt 0) { 'Red' } elseif ($warn -gt 0) { 'Yellow' } else { 'Green' })
Write-Host '以上全部离线可验。剩下一条只能靠一次注销（比重启快）：登录后确认应用静默起来、' -ForegroundColor DarkGray
Write-Host '托盘有图标、没有窗口弹出来、唤出键能用。这一条脚本代替不了。' -ForegroundColor DarkGray
Write-Host ''

if ($fail -gt 0) { exit 1 }
exit 0
