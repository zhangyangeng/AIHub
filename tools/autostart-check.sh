#!/usr/bin/env bash
#
# 检查 macOS 的开机自启（LaunchAgent）配得对不对，可选模拟一次登录。
#
# 为什么需要它：Windows 写完注册表就生效，macOS 要等 launchd 在**登录时**
# 扫 ~/Library/LaunchAgents 才认。所以「文件在不在」和「会不会起来」是两件事，
# 而且三种写错的 plist 长着一副「配好了」的样子：
#   - ProgramArguments 写成 .app 而不是 .app/Contents/MacOS/xxx（launchd 当目录执行）
#   - 路径指向 /Volumes/...（从 dmg 里直接双击运行，卷一卸载就失效）
#   - 少了 RunAtLoad（文件合法，但登录时什么也不会发生）
#
# 用法：
#   bash tools/autostart-check.sh             # 只读检查，不启动应用
#   bash tools/autostart-check.sh --launch    # 再 bootstrap 一次，验静默启动与唤出
#
# 退出码：0 = 全通过；1 = 有 FAIL。
# 「没开自启」是正常状态，不算 FAIL —— 所以刚装完跑一遍应该是绿的。
set -u

if [ "$(uname -s)" != "Darwin" ]; then
  echo "跳过：这个检查只在 macOS 上有意义（Windows 用 tools/autostart-check.ps1）"
  exit 0
fi

LABEL="io.github.wrysmile.aihub"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
CONFIG="$HOME/Library/Application Support/Aihub/config.json"
VIEWS="$HOME/Library/Application Support/Aihub/WebViews"

fail=0
pass() { echo "  ✓ $1"; }
bad() { echo "  ✗ $1"; fail=$((fail + 1)); }
note() { echo "    $1"; }

# 从一个 plist / json 里取 keypath，取不到就输出空（plutil 会往 stderr 抱怨）
pick() {
  plutil -extract "$2" raw -o - "$1" 2>/dev/null || true
}

echo "== 配置 =="
want="no"
if [ -f "$CONFIG" ]; then
  if [ "$(pick "$CONFIG" autoStart | tr 'A-Z' 'a-z')" = "true" ]; then
    want="yes"
  fi
  pass "autoStart = $want"
  note "$CONFIG"
else
  note "还没有 $CONFIG（应用没在这台机器上启动过）"
  pass "autoStart = no（默认值）"
fi

have="no"
[ -f "$PLIST" ] && have="yes"

echo "== 启动项 =="
EXE=""
if [ "$want" = "no" ] && [ "$have" = "no" ]; then
  pass "没有启动项，和配置一致（没开自启，这是正常状态）"
elif [ "$want" = "yes" ] && [ "$have" = "no" ]; then
  bad "配置说开着，系统里没有启动项"
  note "重新拨一次开关；或者下次启动应用时 reconcile 会补上"
elif [ "$want" = "no" ] && [ "$have" = "yes" ]; then
  bad "配置说关着，系统里还留着启动项"
  note "把开关来回拨一次（开→关）会清掉"
fi

if [ "$have" = "yes" ]; then
  pass "存在 $PLIST"

  if plutil -lint "$PLIST" >/dev/null 2>&1; then
    pass "plist 格式合法"
  else
    bad "plist 格式不合法 —— launchd 会直接忽略这个文件"
  fi

  EXE="$(pick "$PLIST" ProgramArguments.0)"
  if [ -z "$EXE" ]; then
    bad "读不到 ProgramArguments[0]"
  else
    note "指向 $EXE"
    case "$EXE" in
      /Volumes/*)
        bad "路径在 /Volumes 下 —— 程序是从 dmg 里直接运行的，重启后这个卷就没了，登录时静默失败"
        note "把 Aihub.app 拖到「应用程序」，再从那里重新打开开关"
        ;;
    esac
    case "$EXE" in
      */Contents/MacOS/*) pass "指向 .app 里的可执行文件（不是 .app 本身）" ;;
      *.app) bad "写成 .app 了 —— launchd 会当目录执行，登录时什么也不会发生" ;;
    esac
    if [ -x "$EXE" ]; then
      pass "文件存在且可执行"
    else
      bad "文件不存在或不可执行（换过安装位置？重新开关一次会自动重写）"
    fi
  fi

  # 这个参数决定这一份进程「开机进后台、不露脸」，漏了就会像手动启动那样弹出来
  ARG="$(pick "$PLIST" ProgramArguments.1)"
  if [ "$ARG" = "--autostart" ]; then
    pass "带 --autostart"
  else
    bad "缺少 --autostart（当前是「${ARG}」）—— 登录后会直接弹出窗口"
  fi

  if [ "$(pick "$PLIST" RunAtLoad | tr 'A-Z' 'a-z')" = "true" ]; then
    pass "RunAtLoad = true"
  else
    bad "没有 RunAtLoad —— 文件在，但登录时不会拉起"
  fi

  if [ -n "$(pick "$PLIST" KeepAlive)" ]; then
    bad "出现了 KeepAlive —— 进程退出后会被反复拉起，不能加"
  else
    pass "没有 KeepAlive"
  fi
fi

# ---------------------------------------------------------------------------
# --launch：bootstrap 一次，等价于「系统刚登录完」
# ---------------------------------------------------------------------------
if [ "${1:-}" = "--launch" ]; then
  echo "== 模拟登录（launchctl bootstrap）=="
  if [ -z "$EXE" ] || [ ! -x "$EXE" ]; then
    bad "没有可用的启动项，跳过（先在设置里打开「开机自启」）"
    echo
    echo "共 $fail 项 FAIL"
    exit 1
  fi

  # 已经在跑的那一份会让 bootstrap 起来的实例被单实例插件顶掉，
  # 量到的是旧进程的窗口状态，测不出「自启是不是静默」。
  if pgrep -f "$EXE" >/dev/null 2>&1; then
    note "先关掉正在运行的实例（配置和登录态都在磁盘上，不会丢）"
    pkill -f "$EXE" 2>/dev/null || true
    sleep 1
  fi
  # 先卸再装：重复 bootstrap 会报 "service already loaded"，读到的还是旧状态
  launchctl bootout "gui/$UID/$LABEL" >/dev/null 2>&1 || true
  if ! launchctl bootstrap "gui/$UID" "$PLIST" 2>/dev/null; then
    bad "bootstrap 失败 —— 手动跑一次看报错：launchctl bootstrap gui/\$UID \"$PLIST\""
    echo
    echo "共 $fail 项 FAIL"
    exit 1
  fi
  pass "已加载（launchd 会按 RunAtLoad 立刻拉起一份）"

  pid=""
  for _ in $(seq 1 20); do
    sleep 0.5
    pid="$(pgrep -f "$EXE" | head -1)"
    [ -n "$pid" ] && break
  done

  if [ -z "$pid" ]; then
    bad "进程没起来（看系统日志：log show --last 2m --predicate 'process == \"launchd\"'）"
  else
    pass "进程已启动（pid $pid）"

    sleep 1
    # lsappinfo 比 System Events 稳：收掉 Dock 之后应用是 Accessory 状态，
    # AppleScript 有时压根找不到这个进程
    vis="$(lsappinfo info -only visible "$pid" 2>/dev/null || true)"
    case "$vis" in
      *"=true"*) bad "窗口露脸了 —— 自启应该只留菜单栏图标，不该抢焦点" ;;
      *"=false"*) pass "窗口不可见（静默进后台）" ;;
      *) bad "读不到窗口可见性（lsappinfo 输出：${vis:-空}）" ;;
    esac

    views=0
    [ -d "$VIEWS" ] && views="$(ls -1 "$VIEWS" | wc -l | tr -d ' ')"
    if [ "$views" -eq 0 ]; then
      pass "没有提前建站点视图（0 个，省内存的意图对得上）"
    else
      bad "建了 $views 个站点视图 —— 自启时应该等第一次唤出再建"
    fi

    echo "== 唤出 =="
    # 第二实例走单实例插件那条路：把已有窗口叫出来，自己退出
    "$EXE" >/dev/null 2>&1 &
    sleep 4

    vis="$(lsappinfo info -only visible "$pid" 2>/dev/null || true)"
    case "$vis" in
      *"=true"*) pass "窗口被唤出" ;;
      *) bad "唤出后窗口仍不可见（${vis:-读不到}）" ;;
    esac

    views=0
    [ -d "$VIEWS" ] && views="$(ls -1 "$VIEWS" | wc -l | tr -d ' ')"
    if [ "$views" -gt 0 ]; then
      pass "唤出后补建了 $views 个站点视图"
    else
      bad "唤出后仍然没有站点视图 —— 布局没补上"
    fi
  fi

  echo "== 收尾 =="
  launchctl bootout "gui/$UID/$LABEL" >/dev/null 2>&1 || true
  pass "已从 launchd 卸载（plist 保留，开关状态不变）"
  note "进程不杀：它就是正常该一直跑着的那一份"
fi

echo
if [ "$fail" -eq 0 ]; then
  echo "全部通过"
  exit 0
fi
echo "共 $fail 项 FAIL"
exit 1
