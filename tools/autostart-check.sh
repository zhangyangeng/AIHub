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
BUNDLE_ID="io.github.wrysmile.aihub"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
CONFIG="$HOME/Library/Application Support/Aihub/config.json"
APP_NAME="Aihub"

fail=0
pass() { echo "  ✓ $1"; }
bad() { echo "  ✗ $1"; fail=$((fail + 1)); }
note() { echo "    $1"; }

# 从一个 plist / json 里取 keypath，取不到就输出空（plutil 会往 stderr 抱怨）
pick() {
  plutil -extract "$2" raw -o - "$1" 2>/dev/null || true
}

# ---------------------------------------------------------------------------
# 窗口可见性探针
#
# 系统没有现成的命令行工具能问「这个 pid 现在有窗口显示在屏幕上」：
#   - lsappinfo 的 -only visible 在当前 macOS 上不受支持，只会回一堆 [ NULL ]
#   - System Events 的 count windows 要辅助功能权限，SSH 会话里会报 -25211
# 所以编译一个 30 行的 CGWindowList 探针，编一次缓存起来。判据是「屏幕上、
# 宽高都 >= 200pt 的窗口」：
#   - 菜单栏 / 提示条那种 1512x33 的窄条不算
#   - 开了置顶时窗口会被抬到 layer=5，不能只看 layer 0（踩过）
# ---------------------------------------------------------------------------
WPROBE="${TMPDIR:-/tmp}/aihub-wprobe"
build_probe() {
  [ -x "$WPROBE" ] && return 0
  # swiftc 不一定在 PATH 里，得让 xcrun 去 CommandLineTools 里找
  command -v xcrun >/dev/null 2>&1 || return 1
  xcrun --find swiftc >/dev/null 2>&1 || return 1
  cat > "$WPROBE.swift" <<'SWIFT'
import Foundation
import CoreGraphics

let pid = Int32(CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "-1") ?? -1
guard let info = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] else {
    print("ERR"); exit(2)
}
var n = 0
for w in info {
    guard (w[kCGWindowOwnerPID as String] as? Int32) == pid else { continue }
    let b = w[kCGWindowBounds as String] as? [String: Any] ?? [:]
    let width = (b["Width"] as? Double) ?? 0
    let height = (b["Height"] as? Double) ?? 0
    guard width >= 200, height >= 200 else { continue }
    n += 1
}
print(n)
exit(0)
SWIFT
  xcrun swiftc -O "$WPROBE.swift" -o "$WPROBE" >/dev/null 2>&1
}

# 返回该 pid 在屏窗口数；探针不可用时返回空
on_screen() {
  [ -x "$WPROBE" ] || return 0
  "$WPROBE" "$1" 2>/dev/null | tail -1
}

# 应用名下挂着的 WebKit 页面进程数。外壳自己占 1 个，每多一个站点视图就多 1 个。
# 这是「有没有提前建站点视图」唯一可靠的信号：
# `~/Library/Application Support/Aihub/WebViews/*` 是每个站点一份、跨次启动
# 一直留着的目录，数它的个数只会数到上次的残留（踩过，误报过一次）。
page_procs() {
  lsappinfo list 2>/dev/null | grep -c "\"$APP_NAME Web Content\""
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

  if ! build_probe; then
    note "没有 xcrun/swiftc，窗口可见性改用 WebKit 页面进程数判断（装 Xcode 命令行工具后更准）"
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

    # 外壳本身要加载，站点视图是等唤出才建的，给几秒让启动流程走完
    sleep 3
    pages="$(page_procs)"
    windows="$(on_screen "$pid")"

    if [ -n "$windows" ]; then
      if [ "$windows" -eq 0 ]; then
        pass "窗口没有显示在屏幕上（静默进后台）"
      else
        bad "有 $windows 个窗口显示在屏幕上 —— 自启应该只留菜单栏图标，不该抢焦点"
      fi
    else
      note "跳过窗口检查（探针不可用）"
    fi

    # 外壳自己 1 个；多出来的一定是站点视图
    if [ "$pages" -le 1 ]; then
      pass "没有提前建站点视图（WebKit 页面进程 $pages 个，只有外壳）"
    else
      bad "建了站点视图（WebKit 页面进程 $pages 个，外壳只占 1 个）—— 自启时应该等第一次唤出再建"
    fi

    echo "== 唤出 =="
    # 第二实例走单实例插件那条路：把已有窗口叫出来，自己退出
    "$EXE" >/dev/null 2>&1 &
    sleep 5

    windows="$(on_screen "$pid")"
    if [ -n "$windows" ]; then
      if [ "$windows" -ge 1 ]; then
        pass "窗口被唤出（屏上 $windows 个）"
      else
        bad "唤出后窗口仍不在屏幕上"
      fi
    fi

    pages_now="$(page_procs)"
    if [ "$pages_now" -gt "$pages" ]; then
      pass "唤出后补建了站点视图（页面进程 $pages → $pages_now）"
    else
      bad "唤出后没有补建站点视图（页面进程仍是 $pages_now 个）—— 布局没补上"
    fi
  fi

  echo "== 收尾 =="
  launchctl bootout "gui/$UID/$LABEL" >/dev/null 2>&1 || true
  pass "已从 launchd 卸载（plist 保留，开关状态不变）"
  note "bootout 会连带结束这份进程，这是预期行为，不是脚本杀的"
fi

echo
if [ "$fail" -eq 0 ]; then
  echo "全部通过"
  exit 0
fi
echo "共 $fail 项 FAIL"
exit 1
