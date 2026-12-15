#!/usr/bin/env bash
# lane: static
# deps: none
# cell-stamp: untraced — 这一格要扫整棵 /proc；在每个 openat 上记一行把 35 秒的量放大到 805 秒（2026-12-11 实测），作用域账买不到这点复用。
# principle: feedback_a_counter_incremented_inside_a_pipeline_is_lost_and_its_zero_reads_as_a_measurement
# principle: feedback_a_generation_is_the_hash_not_the_file_that_carries_it
# principle: feedback_a_tier_held_back_must_name_itself_in_the_ending
# principle: feedback_a_state_file_records_runs_not_plans
# Deterministic gate for the host build-cache reclaimer.
#
# The reclaimer deletes files, so every judgement it makes has to be provable
# here, on fixtures, before it ever runs on a real work root. What is asserted:
# it refuses to guess a work root, it does nothing below the trigger, it
# escalates tier by tier and stops at the floor, it never touches a directory
# that merely is named `target`, and it leaves a tree alone while a process is
# building into it — by name and by an open file descriptor, which are two
# different legs of that judgement.
#
# The floor is what makes the tier order worth anything: reaching it is the
# reason the full-rebuild tier is not run. A real filesystem cannot be told to
# sit at 80% and then at 40% between two tiers, so the reading itself is the
# injected part, and the rest of the run is real.
#
# The zombie branch is 6b; the live-but-unreadable branch is 6b2 (a
# non-dumpable process, added with 771e9f6d4); the pid that vanishes between the
# listing and the read is 6d, deterministic through a fake `ps -u` snapshot and
# a marker that proves the fake was actually called.
#
# The suite runs a copy of the script from a throwaway repo rather than the
# checkout in place, and that is a consequence of one of the judgements under
# test: the deletion path refuses to run anything but the committed version of
# the file, so a checkout with an edit in progress -- which is exactly the state
# a suite is run in -- would refuse every run. The copy is asserted byte-equal to
# the checkout's file, so what is exercised is still the code under test; what
# moves is only the version identity, which the fixture has to control to be able
# to test the refusal at all.
set -euo pipefail

# The fixture below runs `git init`. Called from a git hook, git hands us the
# caller's GIT_DIR/GIT_WORK_TREE/GIT_INDEX_FILE, and an init under them lands in
# that tree instead of the fixture. Clear them at file scope; anything that has
# to carry them on purpose sets them on the command line.
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_COMMON_DIR COGNEVA_COMMIT_INDEX

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
gc="${repo}/deploy/scripts/host-target-gc.sh"
fail() { echo "FAIL: $*"; exit 1; }

# A stand-in for a running `cargo`: an ordinary program copied under that name,
# because the gate matches a builder by process name and the name is the file's.
#
# Not `sleep`. On the runners whose coreutils is the multi-call build (the
# Ubuntu 26 image), a copy of `sleep` dispatches on argv[0] and dies with
# "coreutils: unknown program 'cargo'" -- the process never appears, and every
# assertion below it would hold while measuring nothing. The self-check after
# the first pair is what makes that a failure instead of a silent pass; this is
# what keeps it from happening at all. bash answers to whatever its file is
# called, and it is the one program this file already assumes.
#
# Never a single command in the `-c` script: bash execs the last one in place,
# and the process name would follow the exec.
fake_cargo() {
  mkdir -p "$(dirname "$1")"
  cp "$(command -v bash)" "$1"
}

# The fixtures sit on a filesystem the host's own reclaimer does not judge.
# The installed carrier (cogneva-host-target-gc.timer, twice an hour) enumerates
# from the filesystem root and treats any tree carrying cargo's tag as a
# candidate. On 2026-11-08 a run that had started at 08:43 was still enumerating
# at 09:03 and released the stale artifact and the incremental directory of
# these very fixtures while this suite was judging them; the verdict was "3
# trees carry 3 stale artifacts, 0 left, expected 2" on a tree nobody had
# changed, and the run's own journal names the /tmp trees it cleared. A
# reclaimer only touches candidates on the filesystem its work root is on, so a
# tmpfs puts the fixtures out of its reach through the mechanism under test
# (fs_identity) rather than through timing: nothing is left to race.
fixture_root=""
for candidate in /dev/shm "/run/user/$(id -u)"; do
  [ -d "${candidate}" ] && [ -w "${candidate}" ] || continue
  [ "$(stat -f -c %T "${candidate}" 2>/dev/null || true)" = tmpfs ] || continue
  case "$(findmnt -no OPTIONS --target "${candidate}" 2>/dev/null || true)" in
  *noexec*) continue ;;
  esac
  fixture_root="${candidate}"
  break
done
if [ -n "${fixture_root}" ]; then
  work="$(TMPDIR="${fixture_root}" mktemp -d)"
else
  work="$(mktemp -d)"
  printf 'note: no tmpfs for the fixtures; an ambient reclaimer can release these bytes mid-suite\n' >&2
fi
# Ways out of that reach are not the same reading as being out of it: say which
# one this run had, so a red can be read for what it is instead of looking like
# a property of the script under test.
if [ "$(stat -f -c %T "${work}")" = "$(stat -f -c %T "${repo}")" ]; then
  printf 'note: fixtures share the filesystem of the checkout the host reclaimer judges\n' >&2
fi
fake_pids=()
# The slot gate's directory is read by every run of the script under test (it
# is where a run that has started but not compiled yet says which tree it is
# about to read). Point every run at a fixture directory: on a host that is
# running a gate -- which is exactly the host this suite runs on -- the real
# one would otherwise put *its* live runs into the readings and every assertion
# about `left_alone` would depend on what else the machine was doing.
export COGNEVA_BUILD_GATE_LOCK_DIR="${work}/gate"
cleanup() {
  for pid in "${fake_pids[@]+"${fake_pids[@]}"}"; do kill "${pid}" 2>/dev/null || true; done
  rm -rf "${work}"
}
trap cleanup EXIT

fixture_repo="${work}/repo"
mkdir -p "${fixture_repo}/scripts"
cp "${gc}" "${fixture_repo}/scripts/host-target-gc.sh"
cmp -s "${gc}" "${fixture_repo}/scripts/host-target-gc.sh" \
  || fail "副本与检出里的脚本不一致；那测的就不是被测的代码"
git -C "${fixture_repo}" init -q
git -C "${fixture_repo}" -c user.email=gate@example.invalid -c user.name=gate \
  add scripts/host-target-gc.sh
git -C "${fixture_repo}" -c user.email=gate@example.invalid -c user.name=gate \
  commit -qm 'the reclaimer under test'
gc_run="${fixture_repo}/scripts/host-target-gc.sh"

# 速率刹车的默认夹具：每拍都低于任何界，现有用例不受真实宿主 /proc 状态影响；
# 速率刹车自己的用例在命令行显式覆盖这个变量。
cat >"${work}/rate-calm" <<'EOF'
#!/usr/bin/env bash
echo '0 100 1000 500 0 30'
EOF
chmod +x "${work}/rate-calm"
export COGNEVA_TARGET_GC_RATE_READER="${work}/rate-calm"

readonly signature='Signature: 8a477f597d28d172789f06886806bc55'

# --- fixtures ----------------------------------------------------------------
# A cache tree carrying a stale artifact, a fresh one, an incremental cache, a
# coverage profile and a profile directory.
new_tree() { # name, tag signature (empty: no tag at all)
  local root="$work/host/$1"
  mkdir -p "${root}/target/debug/deps" "${root}/target/debug/incremental/x" \
    "${root}/target/llvm-cov-target/debug/deps"
  printf 'same bytes\n' >"${root}/target/debug/deps/libstale.rlib"
  touch -d '10 days ago' "${root}/target/debug/deps/libstale.rlib"
  printf 'same bytes\n' >"${root}/target/debug/deps/libfresh.rlib"
  printf 'same bytes\n' >"${root}/target/debug/incremental/x/dep-graph.bin"
  printf 'same bytes\n' >"${root}/target/llvm-cov-target/debug/deps/instrumented"
  if [ -n "$2" ]; then
    printf '%s\n' "$2" >"${root}/target/CACHEDIR.TAG"
    # Aged like the real thing. Cargo writes the tag once, when it makes the
    # tree, so in every real cache it is the oldest file there is -- which makes
    # it the first file an age filter matches. A fixture whose tag was written
    # now made every assertion about the tag vacuous: the first version of this
    # gate passed while the stale tier was deleting tags on real trees.
    touch -d '10 days ago' "${root}/target/CACHEDIR.TAG"
  fi
  printf '%s\n' "${root}/target"
}

tagged="$(new_tree tagged "${signature}")"
untagged="$(new_tree untagged 'Signature: 00000000000000000000000000000000')"
byname="$(new_tree byname "${signature}")"
byopen="$(new_tree byopen "${signature}")"

run_gc() { # env assignments as arguments
  # The bound is what keeps a gate from reaching the machine it runs on: the
  # caches are enumerated from the judged filesystem, so without it a run of
  # this suite would release every real cache on it -- which the first version
  # of that enumeration did. The bound is also asserted, below.
  env "${@}" COGNEVA_HOST_WORK_ROOT="$work/host" \
    COGNEVA_TARGET_GC_DELETE_UNDER="$work/host" \
    COGNEVA_TARGET_GC_STATE="$work/state.json" \
    bash "${gc_run}" 2>&1
}

# --- 1) it refuses to guess --------------------------------------------------
if env -u COGNEVA_HOST_WORK_ROOT bash "${gc_run}" >"${work}/out" 2>&1; then
  fail "工作根没设时仍然跑完了；它会去猜一个目录，而猜错的那次是删文件"
fi
grep -q 'COGNEVA_HOST_WORK_ROOT is unset' "${work}/out" \
  || fail "拒绝的理由没说清是缺工作根：$(cat "${work}/out")"

if run_gc COGNEVA_TARGET_GC_TRIGGER_PCT=50 COGNEVA_TARGET_GC_FLOOR_PCT=70 >"${work}/out"; then
  fail "地板高于触发线时仍然跑完了；迟滞带被反过来，每次都会删到地板以下"
fi
grep -q 'must sit above the floor' "${work}/out" \
  || fail "没有拒绝地板高于触发线：$(cat "${work}/out")"

# --- 2) below the trigger nothing happens, and it still looks ------------------
# "Nothing happens" is about the files; what the run reports is the inventory it
# can see, and it reports it on these runs too. A count that only exists on the
# days the disk is full cannot show a cache that stopped being visible -- which is
# how one drifts out of reach while every reading says zero, and the zero is the
# absence of a reading rather than an absence of caches.
out="$(run_gc COGNEVA_TARGET_GC_PROFILE_TRIGGER_PCT=100 COGNEVA_TARGET_GC_TRIGGER_PCT=100)"
grep -q 'outcome=below_trigger' <<<"${out}" || fail "触发线以下没动作时没有报 below_trigger：${out}"
[ -f "${tagged}/debug/deps/libstale.rlib" ] \
  || fail "低于触发线时仍删了文件；判定门没关住"
grep -qE 'caches=[1-9]' <<<"${out}" \
  || fail "低于触发线时没有点出它能看到的缓存；「没看过」被写成了「没有缓存」：${out}"

# --- 3) the first tier releases what is stale and stops at the floor ---------
# The reading starts above the trigger and comes back below the floor as soon as
# the first stale artifact is gone, which is the whole point of the tiers: the
# run must stop, not carry on to the tier that costs a full rebuild of the tree.
# Which tree that first artifact belonged to is not part of the contract: the
# enumeration order decides it. The reclaimer sorts its candidates precisely so
# that order is a property of the decision rather than of the filesystem, and
# the assertions below are written to survive either order anyway -- an earlier
# version asserted that every tree gets its turn before the floor is reached,
# which is the opposite of the property under test and passed or failed by
# readdir order alone (it passed here and failed in CI).
# The release that ends the pass is the one that leaves the count one short of
# what it started at, and what that rules out is the run sweeping every tree
# regardless of the floor.
#
# The injected reading counts the whole candidate set -- every tree carrying the
# signed cache tag -- and not a pair of tree names. It used to name two of the
# three, which made the verdict depend on the order the candidates are sorted
# in: a release that took the third tree left the reading above the floor, the
# run carried on, and a second artifact went. That is the whole of the
# "passes alone, red in the suite" shape this test had (diagnosed 2026-10-29 by
# the session watching the rollout, which reproduced neither verdict).
signed=("${tagged}" "${byname}" "${byopen}")
signed_list="${tagged} ${byname} ${byopen}"
reader="${work}/reader"
cat >"${reader}" <<EOF
#!/usr/bin/env bash
# Above the trigger while every candidate still carries its stale artifact, below
# the floor as soon as one of them has lost it.
n=0
for tree in ${signed_list}; do
  if [ -e "\${tree}/debug/deps/libstale.rlib" ]; then n=\$((n + 1)); fi
done
if [ "\${n}" -ge ${#signed[@]} ]; then echo '800000 80'; else echo '400000 40'; fi
EOF
chmod +x "${reader}"
out="$(run_gc COGNEVA_TARGET_GC_DISK_READER="${reader}" \
  COGNEVA_TARGET_GC_TRIGGER_PCT=70 COGNEVA_TARGET_GC_FLOOR_PCT=50)"
grep -q 'outcome=released' <<<"${out}" || fail "够到地板后没有报 released：${out}"
grep -q 'after=40%' <<<"${out}" || fail "释放后的读数是注入的 40%，没有如实报出来：${out}"
grep -q 'not from the filesystem' <<<"${out}" \
  || fail "换过读数来源没有说明；用替代读数做的判定会和真读数长得一样：${out}"
remaining=0
for tree in "${signed[@]}"; do
  if [ -f "${tree}/debug/deps/libstale.rlib" ]; then remaining=$((remaining + 1)); fi
done
[ "${remaining}" -eq "$((${#signed[@]} - 1))" ] \
  || fail "${#signed[@]} 棵候选树里剩 ${remaining} 份过期产物，应为 $((${#signed[@]} - 1))：够到地板后还在往下删，或者第一档一份都没删掉
--- the run said ---
${out}"
for tree in "${signed[@]}"; do
  [ -f "${tree}/debug/deps/libfresh.rlib" ] \
    || fail "第一档删掉了刚写过的产物（${tree}）；这会把下一次构建变成全量重编"
  [ -d "${tree}/debug/incremental" ] \
    || fail "够到地板后还是动了第二档（${tree}）；分级释放的意义就在于停手"
  [ -d "${tree}/llvm-cov-target" ] || fail "够到地板后还是动了第三档（${tree}）"
done

# --- 4) a directory named target without cargo's tag is not a candidate ------
[ -d "${untagged}/debug/deps" ] \
  || fail "没有 cargo 缓存标签的目录被当成候选删掉了；名字不是证据"

# --- 5) escalating: every tier, and the tree keeps its tag -------------------
# The reading here is the real one, and a real filesystem does not fall to 0%
# because a fixture was deleted: the run has to walk every tier, then say the
# floor was out of reach instead of pretending it got there.
out="$(run_gc COGNEVA_TARGET_GC_PROFILE_TRIGGER_PCT=1 COGNEVA_TARGET_GC_TRIGGER_PCT=1 COGNEVA_TARGET_GC_FLOOR_PCT=0)"
grep -q 'outcome=floor_unreachable' <<<"${out}" \
  || fail "全档跑完没够到地板时没有报 floor_unreachable：${out}"
grep -q 'cache is not what is filling' <<<"${out}" \
  || fail "够不到地板时没有把「缓存不是原因」说出来：${out}"
[ -e "${tagged}/debug/incremental" ] && fail "第二档没有删掉增量缓存"
[ -e "${tagged}/llvm-cov-target" ] && fail "第三档没有删掉覆盖率目录"
[ -e "${tagged}/debug" ] && fail "第四档没有删掉 profile 目录"
[ -f "${tagged}/CACHEDIR.TAG" ] \
  || fail "连缓存标签都删了；下一次运行会看不到这棵树"
[ -d "${untagged}/debug/deps" ] || fail "无标签的那棵树在全档运行里被动了"
# And the tree is still a candidate on the next run, which is the part that
# matters: cargo never writes a missing tag again, so a tree that lost its label
# is one no later run can release and no rebuild repairs. The tag surviving is
# the difference between a cache this mechanism drained over several runs and one
# it can never touch again.
out="$(run_gc COGNEVA_TARGET_GC_DRY_RUN=1 COGNEVA_TARGET_GC_PROFILE_TRIGGER_PCT=1 COGNEVA_TARGET_GC_TRIGGER_PCT=1 COGNEVA_TARGET_GC_FLOOR_PCT=0)"
grep -q "candidate ${tagged}:" <<<"${out}" \
  || fail "整轮释放之后这棵树不再是候选；标签没了，后面的运行就永远看不到它：${out}"

# --- 6) a tree being built into is left alone --------------------------------
# The trees the previous run released are refilled: this section deletes on its
# own terms, and an empty tree could not tell a held tree from a released one.
byname="$(new_tree byname "${signature}")"
byopen="$(new_tree byopen "${signature}")"
# Leg one: a process that builds, recognised by its name, sitting in its own
# worktree — the tree it writes follows from its working directory.
fake_cargo "${work}/cargo"
( cd "${byname}" && exec "${work}/cargo" -c 'sleep 60; :' ) &
fake_pids+=("$!")
# Leg two: a process that builds with its working directory somewhere else,
# writing into this tree — visible only through an open file descriptor. An fd
# is inherited across exec, so the process really holds this file open.
( cd "${work}" && exec 8<"${byopen}/debug/deps/libstale.rlib" && exec "${work}/cargo" -c 'sleep 60; :' ) &
fake_pids+=("$!")
# 这一格只等**自己那两个**写者起来：全机 `pgrep -x cargo` 在整门运行时会数到别人
# 正在跑的构建，于是它一上来就满足、假写者还没 exec 就往下走——下面几条断言量的
# 其实是「没有写者时回收器做了什么」，负载下才露出来（2026-11-30 整门实测）。
fake_alive=0
for _ in 1 2 3 4 5 6 7 8 9 10; do
  fake_alive=0
  for pid in "${fake_pids[@]}"; do
    [ "$(cat "/proc/${pid}/comm" 2>/dev/null)" = cargo ] && fake_alive=$((fake_alive + 1))
  done
  [ "$fake_alive" -ge 2 ] && break
  sleep 0.5
done
[ "$fake_alive" -ge 2 ] \
  || fail "自检失败：自己这两个写者进程没起来（不是全机数不到 cargo），下面几条断言会永远通过"

# The floor is out of reach here, so every tier runs; being in use has to hold
# across all of them, not just the cheap one.
out="$(run_gc COGNEVA_TARGET_GC_PROFILE_TRIGGER_PCT=1 COGNEVA_TARGET_GC_TRIGGER_PCT=1 COGNEVA_TARGET_GC_FLOOR_PCT=0)"
grep -q "leaving ${byname} alone: pid" <<<"${out}" \
  || fail "按进程名判的写者没有挡住清扫：${out}"
[ -f "${byname}/debug/deps/libstale.rlib" ] \
  || fail "有构建正在写入的树被删了；按进程名的判据 fail-open"
[ -d "${byname}/debug/incremental" ] || fail "被占用的树在第二档还是被动了"
[ -d "${byopen}/debug" ] || fail "被占用的树在第四档还是被动了"
grep -q "leaving ${byopen} alone: pid" <<<"${out}" \
  || fail "只看 cwd 的判据漏掉了从别处写进来的构建（${byopen}）：${out}"
[ -f "${byopen}/debug/deps/libstale.rlib" ] \
  || fail "持有该树内文件描述符的构建被无视了；fd 那条腿 fail-open"
grep -q 'unreadable=0' <<<"${out}" || fail "无法归属的进程没有被单列成读数：${out}"

# A tree left alone is a *refusal*, and a refusal printed only as a journal line
# leaves the ending claiming a finding it does not have. The run above reached
# every tier and touched neither tree; its last line has to say that, and the
# state has to carry the count -- a reader selecting by outcome sees
# `floor_unreachable` and nothing else.
grep -q 'left_alone=2' <<<"${out}" \
  || fail "被写者挡住的两棵树没有进结局读数；读者看到的是「便宜档没东西可删」：${out}"
python3 - "${work}/state.json" <<'PY' || fail "状态文件里没有 left_alone，按 outcome 取行的读者永远看不见这次拒绝"
import json, sys
state = json.load(open(sys.argv[1]))
assert state.get("left_alone") == 2, state
PY
grep -q 'kept out of 2 tree(s)' <<<"${out}" \
  || fail "结局文案把「没轮到我」说成了「缓存不是原因」：${out}"
if grep -q 'the build cache is not what is filling this filesystem' <<<"${out}"; then
  fail "树被写者挡着的同时宣称缓存不是原因；这是把拒绝当成了结论：${out}"
fi

# --- 6b) a process that ended is not a process we cannot attribute -----------
# The probe can read `/proc/<pid>` and fail to read `/proc/<pid>/cwd` for two
# reasons that call for opposite answers: the process is there and out of reach
# (fail the run closed), or the process ended while this pass was reading it --
# the kernel tears the address space down before the pid goes away. A build is
# processes ending constantly, so reading the second as the first aborts the run
# on ordinary churn, which is to say on the runs a full disk makes likely.
#
# This holds a real one: a child named `cargo` that has exited while its parent
# keeps it unreaped, so `/proc/<pid>` is there, `/proc/<pid>/cwd` is not
# readable, and the state line says `Z`. The other half -- a live process whose
# files cannot be read -- still fails the run closed, and is not asserted here
# because building it would take a mount namespace this gate does not have.
# A copy of its own: the run above is still executing `${work}/cargo`, and
# writing over a file that is being executed is ETXTBSY.
mkdir -p "${work}/zombie"
fake_cargo "${work}/zombie/cargo"
python3 - "${work}/zombie/cargo" "${work}/zombie/pid" <<'PY' &
import subprocess, sys, time
child = subprocess.Popen([sys.argv[1], "-c", "exit 0"])  # exits at once, and is never waited for
with open(sys.argv[2], "w") as f:
    f.write("%d\n" % child.pid)
time.sleep(600)  # holds it far longer than the poll below is allowed to take
PY
fake_pids+=("$!")
# Read the child's own pid instead of taking a snapshot of the process table.
# `ps -eo stat=,comm=` is a fork plus a walk of every process, and on a host
# running several gates at once that walk is what ran out of time: the zombie
# was there the whole time, the check just never looked early enough (2026-11-09,
# this case red inside a whole-gate run and green on its own). Two opens answer
# the same two questions the snapshot did -- is it stopped (`State: Z`) and is it
# called cargo (`comm`) -- and the name half still has to be read, or a fixture
# whose stand-in lost its name would pass here while asserting nothing below.
#
# The deadline is bounded by the holder rather than picked: the parent keeps the
# child for 600 s, so a poll giving up at 120 s is one the holder cannot outlive,
# and the failure it reports says how long it waited.
held=0
deadline=$((SECONDS + 120))
while [ "${SECONDS}" -lt "${deadline}" ]; do
  if [ -s "${work}/zombie/pid" ]; then
    zombie_pid="$(head -n 1 "${work}/zombie/pid")"
    if [ "$(cat "/proc/${zombie_pid}/comm" 2>/dev/null)" = "cargo" ] &&
      grep -q '^State:[[:space:]]*Z' "/proc/${zombie_pid}/status" 2>/dev/null; then
      held=1
      break
    fi
  fi
  sleep 0.2
done
[ "${held}" = 1 ] ||
  fail "自检失败：120 秒内没造出停在 Z 的 cargo（父进程本该把它按住 600 秒），下面这条断言会永远通过"
out="$(run_gc COGNEVA_TARGET_GC_PROFILE_TRIGGER_PCT=1 COGNEVA_TARGET_GC_TRIGGER_PCT=1 COGNEVA_TARGET_GC_FLOOR_PCT=0)"
if grep -q 'a process of ours is unreadable' <<<"${out}"; then
  fail "已经结束、还没被回收的进程被当成了读不到的写者，整轮被中止：${out}"
fi
grep -q 'unreadable=0' <<<"${out}" \
  || fail "结束的进程被计成了无法归属的读数：${out}"

# --- 6b2) a live process of ours whose files cannot be read ------------------
# The other half of 6b: a process that is still running and still out of reach.
# `prctl(PR_SET_DUMPABLE, 0)` is what makes a live process's cwd unreadable to
# its own user (the kernel hands that file to root only), and `PR_SET_NAME`
# makes it answer to `cargo` in the writer snapshot. This is not an exotic
# state: any process that called setuid/setgid or dropped dumpable looks like
# this, and reading it as ordinary churn would clear a tree it is building.
mkdir -p "${work}/unreadable"
python3 - "${work}/unreadable/pid" <<'PY2' &
import ctypes, os, sys, time
libc = ctypes.CDLL(None, use_errno=True)
libc.prctl(15, b"cargo", 0, 0, 0)  # PR_SET_NAME
libc.prctl(4, 0, 0, 0, 0)          # PR_SET_DUMPABLE = 0
with open(sys.argv[1], "w") as f:
    f.write("%d\n" % os.getpid())
time.sleep(600)
PY2
fake_pids+=("$!")
held=0
deadline=$((SECONDS + 30))
while [ "${SECONDS}" -lt "${deadline}" ]; do
  if [ -s "${work}/unreadable/pid" ]; then
    hidden_pid="$(head -n 1 "${work}/unreadable/pid")"
    if [ "$(cat "/proc/${hidden_pid}/comm" 2>/dev/null)" = "cargo" ] &&
      ! readlink "/proc/${hidden_pid}/cwd" >/dev/null 2>&1 &&
      [ -d "/proc/${hidden_pid}" ]; then
      held=1
      break
    fi
  fi
  sleep 0.2
done
[ "${held}" = 1 ] ||
  fail "自检失败：30 秒内没造出「活着但 cwd 读不到」的 cargo，下面这条断言会永远通过"
out="$(run_gc COGNEVA_TARGET_GC_PROFILE_TRIGGER_PCT=1 COGNEVA_TARGET_GC_TRIGGER_PCT=1 COGNEVA_TARGET_GC_FLOOR_PCT=0)"
grep -q 'a process of ours is unreadable' <<<"${out}" \
  || fail "活着但读不到的写者没有让这一轮停下：它可能在清一棵正在被写的树：${out}"
grep -q 'unreadable=1' <<<"${out}" \
  || fail "读不到的写者没有被计成读数：${out}"
# 后面的格子要看到干净的快照：这个夹具活着时每条 run_gc 都会 fail-closed。
kill "${hidden_pid}" 2>/dev/null
waited=0
while [ -d "/proc/${hidden_pid}" ] && [ "${waited}" -lt 10 ]; do
  sleep 0.5
  waited=$((waited + 1))
done
[ -d "/proc/${hidden_pid}" ] &&
  fail "自检失败：读不到的那个夹具进程没被清掉，后面的格子会被它挡成 probe_failed"

# --- 6d) a pid that vanished between the listing and the read ----------------
# The script takes one `ps -u` snapshot and then stats each pid. A pid that exits
# between those two calls is ordinary churn, not a failure to attribute. A fake
# ps hands it a pid that is already gone; the run must stay green and count zero
# unreadable processes. The marker proves the fake was actually called -- the
# earlier fake pgrep passed while the script had moved to `ps`, which is the
# vacuous shape this self-check exists to catch.
mkdir -p "${work}/dead-ps"
dead_marker="${work}/dead-ps-called"
cat >"${work}/dead-ps/ps" <<SH
#!/usr/bin/env bash
: >"${dead_marker}"
printf '%s\n' '999999 deadpid'
SH
chmod +x "${work}/dead-ps/ps"
[ ! -d /proc/999999 ] || fail "自检失败：999999 在 /proc 里存在，下面的消失 pid 夹具不会消失"
out="$(run_gc PATH="${work}/dead-ps:${PATH}" COGNEVA_TARGET_GC_WRITER_PROCESSES=deadpid \
  COGNEVA_TARGET_GC_PROFILE_TRIGGER_PCT=1 COGNEVA_TARGET_GC_TRIGGER_PCT=1 COGNEVA_TARGET_GC_FLOOR_PCT=0)"
[ -f "${dead_marker}" ] \
  || fail "假 ps 根本没被调用：6d 会空转，下面的 unreadable=0 不证明消失 pid 分支"
grep -q 'unreadable=0' <<<"${out}" \
  || fail "扫描期间消失的 pid 被计成了无法归属的读数：${out}"

# --- 6c) a gate run that has started but has not compiled yet ----------------
# A gate takes its `.running` record before its first `cargo` (see
# `lib/gate-run-record.sh`), so there is a window in which it holds the tree its
# next step will read and no process in `writer_processes` is running yet. On
# 2026-11-23 23:44 a reclaim landed in exactly that window: `build/ring-*/out`
# was released, the same gate's `rustc` failed eight seconds later with
# `could not find native static library ring-core`, and cargo's fingerprints
# still called those artifacts fresh (recovery took a `cargo clean -p` per
# package). The record names the run's pid; that pid being alive is what says
# the next build will read this tree.
#
# The stand-in is deliberately *not* named like a builder: a process named
# `cargo` in that worktree would be caught by the by-name leg, and then this
# case would pass with the leg under test removed.
pending="$(new_tree pending "${signature}")"
deadrec="$(new_tree deadrec "${signature}")"
mkdir -p "${COGNEVA_BUILD_GATE_LOCK_DIR}/runs"
fake_cargo "${work}/gate-shell"
( cd "${work}/host/pending" && exec "${work}/gate-shell" -c 'sleep 60; :' ) &
gate_pid=$!
fake_pids+=("${gate_pid}")
waited=0
while [ "${waited}" -lt 10 ]; do
  [ "$(readlink "/proc/${gate_pid}/cwd" 2>/dev/null || true)" = "${work}/host/pending" ] && break
  sleep 0.5
  waited=$((waited + 1))
done
[ "$(readlink "/proc/${gate_pid}/cwd" 2>/dev/null || true)" = "${work}/host/pending" ] \
  || fail "自检失败：待办构建的夹具进程没落到它的工作树里，下面几条断言会永远通过"
gate_tag="$(printf '%s' "${work}/host/pending" | sed 's|^/||; s|/|_|g')"
: >"${COGNEVA_BUILD_GATE_LOCK_DIR}/runs/${gate_tag}-gate-$(date +%s)-${gate_pid}.running"
# And the other half: a record whose run was killed. The pid is gone, so the
# file is evidence of a run that ended, not a build that is about to read the
# tree -- a stale record must not pin a cache forever.
dead_pid="$(bash -c 'printf "%s" "$$"')"
waited=0
while [ -d "/proc/${dead_pid}" ] && [ "${waited}" -lt 10 ]; do
  sleep 0.5
  waited=$((waited + 1))
done
[ -d "/proc/${dead_pid}" ] &&
  fail "自检失败：死记录用的 pid ${dead_pid} 还活着，第二条断言会永远通过"
dead_tag="$(printf '%s' "${work}/host/deadrec" | sed 's|^/||; s|/|_|g')"
: >"${COGNEVA_BUILD_GATE_LOCK_DIR}/runs/${dead_tag}-gate-$(date +%s)-${dead_pid}.running"

out="$(run_gc COGNEVA_TARGET_GC_PROFILE_TRIGGER_PCT=1 COGNEVA_TARGET_GC_TRIGGER_PCT=1 COGNEVA_TARGET_GC_FLOOR_PCT=0)"
grep -q "leaving ${pending} alone: pid ${gate_pid}" <<<"${out}" \
  || fail "开跑还没编译的那一跑没挡住清扫：它的下一次 rustc 会读这棵树（${pending}）：${out}"
[ -f "${pending}/debug/deps/libstale.rlib" ] \
  || fail "待办构建会读的树被删了；记录那条腿 fail-open"
[ ! -e "${deadrec}/debug/deps/libstale.rlib" ] \
  || fail "被杀掉的那一跑的记录把树钉住了；一条旧记录不该永远挡住回收（${deadrec}）：${out}"

# --- 7) no cache at all is a reading, not a failure --------------------------
empty="$work/empty"
mkdir -p "${empty}"
cat >"${work}/reader-full" <<'EOF'
#!/usr/bin/env bash
echo '800000 80'
EOF
chmod +x "${work}/reader-full"
out="$(env COGNEVA_HOST_WORK_ROOT="${empty}" COGNEVA_TARGET_GC_DELETE_UNDER="${empty}" \
  COGNEVA_TARGET_GC_STATE="$work/state-empty.json" \
  COGNEVA_TARGET_GC_DISK_READER="${work}/reader-full" \
  COGNEVA_TARGET_GC_TRIGGER_PCT=70 COGNEVA_TARGET_GC_FLOOR_PCT=50 bash "${gc_run}" 2>&1)"
grep -q 'outcome=floor_unreachable' <<<"${out}" \
  || fail "没有候选时没有报 floor_unreachable：${out}"
grep -q 'cache is not what is filling' <<<"${out}" \
  || fail "够不到地板时没有把「缓存不是原因」说出来：${out}"

# --- 8) a dry run is a plan, at any water level ------------------------------
# The plan is what an operator asks for while deciding, and the asking does not
# wait for the day the disk is above the trigger. So a dry run answers below the
# trigger too, walks every tier (nothing it does can move the reading, so the
# floor never ends the pass), and reports `planned` -- not `released`, which
# would be a statement about a run that did not happen.
dry_tree="$(new_tree dryrun "${signature}")"
cat >"${work}/reader-below" <<'EOF'
#!/usr/bin/env bash
echo '400000 40'
EOF
chmod +x "${work}/reader-below"
# A plan is not a run, so it must not become the last run either. The state file
# is the actor's own reading -- the exported surface reports it as "what the
# reclaimer last decided" -- and a hand-run plan written into it would turn
# "ran, released nothing" into "planned", which is a statement about a run that
# did not happen. Seeded first so that "did not write" and "wrote the same
# bytes" are distinguishable from "never had a file to preserve".
printf '{"last_run":"2026-01-01T00:00:00Z","outcome":"below_trigger","seeded":1}\n' \
  >"${work}/state-dry.json"
seeded_state="$(cksum <"${work}/state-dry.json")"
out="$(env COGNEVA_HOST_WORK_ROOT="$work/host" COGNEVA_TARGET_GC_DELETE_UNDER="$work/host" \
  COGNEVA_TARGET_GC_STATE="$work/state-dry.json" \
  COGNEVA_TARGET_GC_DISK_READER="${work}/reader-below" COGNEVA_TARGET_GC_DRY_RUN=1 \
  COGNEVA_TARGET_GC_PROFILE_TRIGGER_PCT=70 \
  COGNEVA_TARGET_GC_TRIGGER_PCT=70 COGNEVA_TARGET_GC_FLOOR_PCT=50 bash "${gc_run}" 2>&1)"
grep -q 'outcome=planned' <<<"${out}" || fail "dry run 没有报 planned：${out}"
grep -q 'below trigger' <<<"${out}" \
  || fail "dry run 在触发线以下没有说明它给的仍然是计划：${out}"
grep -q 'stale file(s) under' <<<"${out}" \
  || fail "dry run 没有报第一档会释放多少：${out}"
grep -q 'full rebuild of this tree' <<<"${out}" \
  || fail "dry run 没有走到最深的档；计划不等于只走第一步：${out}"
[ -f "${dry_tree}/debug/deps/libstale.rlib" ] || fail "dry run 删了过期产物"
[ -d "${dry_tree}/debug/incremental" ] || fail "dry run 删了增量缓存"
[ -d "${dry_tree}/llvm-cov-target" ] || fail "dry run 删了覆盖率目录"
grep -q 'state left alone' <<<"${out}" \
  || fail "dry run 没有说明它没写状态；沉默地不写与沉默地写了读起来一样：${out}"
[ "$(cksum <"${work}/state-dry.json")" = "${seeded_state}" ] \
  || fail "dry run 覆盖了上一次真运行的读数；计划成了「最近一次运行」：$(cat "${work}/state-dry.json")"

# The size on that line is a reading, and its unit has to be the one every
# other line of the run gets from `du -sk`: KiB. The first version summed
# find's `%s` bytes and handed them straight to human_kb, so a 3.1 GiB scratch
# tree printed as 3.2 TiB -- a plan that reads as "this one tier is enough"
# on a run that would not have moved the disk at all. The fixture is one stale
# file of exactly 2 MiB: a 12-byte file divides down to the same 0.0KiB either
# way and would let the defect through.
sized_root="${work}/host/sized"
mkdir -p "${sized_root}/target/debug/deps"
printf '%s\n' "${signature}" >"${sized_root}/target/CACHEDIR.TAG"
head -c 2097152 /dev/zero >"${sized_root}/target/debug/deps/libbig.rlib"
touch -d '10 days ago' "${sized_root}/target/CACHEDIR.TAG" \
  "${sized_root}/target/debug/deps/libbig.rlib"
out="$(run_gc COGNEVA_TARGET_GC_DISK_READER="${work}/reader-below" COGNEVA_TARGET_GC_DRY_RUN=1 \
  COGNEVA_TARGET_GC_TRIGGER_PCT=70 COGNEVA_TARGET_GC_FLOOR_PCT=50)"
grep -q 'stale file(s) under .*/sized/target (2.0MiB)' <<<"${out}" \
  || fail "计划的字节数不是由字节换成 KiB 再印的：$(grep -o 'stale file(s) under .*' <<<"${out}" | tail -3)"

# A dry run also reports no released bytes, and the reader here moves by 100000
# KiB between calls so that the difference exists: the gap between two readings
# of the whole filesystem is whatever else on the machine was writing, and a
# number printed under `released=` would attribute that traffic to a plan that
# released nothing.
cat >"${work}/reader-moving" <<EOF
#!/usr/bin/env bash
counter="${work}/reader-moving.count"
reads=0
[ -f "\${counter}" ] && reads="\$(cat "\${counter}")"
printf '%s\n' "\$((reads + 1))" >"\${counter}"
if [ "\${reads}" -eq 0 ]; then echo '800000 80'; else echo '700000 70'; fi
EOF
chmod +x "${work}/reader-moving"
out="$(env COGNEVA_HOST_WORK_ROOT="$work/host" COGNEVA_TARGET_GC_DELETE_UNDER="$work/host" \
  COGNEVA_TARGET_GC_STATE="$work/state-dry-moving.json" \
  COGNEVA_TARGET_GC_DISK_READER="${work}/reader-moving" COGNEVA_TARGET_GC_DRY_RUN=1 \
  COGNEVA_TARGET_GC_TRIGGER_PCT=70 COGNEVA_TARGET_GC_FLOOR_PCT=50 bash "${gc_run}" 2>&1)"
grep -q 'outcome=planned' <<<"${out}" || fail "会动的读数下 dry run 没报 planned：${out}"
grep -q 'released=0.0KiB' <<<"${out}" \
  || fail "dry run 把整机的写入量报成了自己释放的字节；「什么都没释放」旁边不该有数字：${out}"

# --- 8b) a cache-like tree with no tag is named, never touched ---------------
# The tag is the evidence that a directory is cargo's, and this script may not
# swap another file in for it -- so a tree that lost its tag cannot be released
# by any run. What it can do is say so, which is the part that has to exist: a
# mechanism that cannot see a tree must not be quiet about it, or the tree simply
# stops existing as far as every reading is concerned while its bytes stay on the
# disk, and the disk fills up exactly as if nothing had been built to prevent it.
# The one confirmed case on this host is the largest cache it has.
new_tree unlabelled '' >/dev/null
printf '{}\n' >"${work}/host/unlabelled/target/.rustc_info.json"
out="$(run_gc COGNEVA_TARGET_GC_PROFILE_TRIGGER_PCT=100 COGNEVA_TARGET_GC_TRIGGER_PCT=100)"
grep -q 'unlabelled=1' <<<"${out}" \
  || fail "无标签的缓存类树没有进读数；看不到的树必须能被读出来：${out}"
grep -q "${work}/host/unlabelled/target" <<<"${out}" \
  || fail "无标签的树没有被点名：${out}"
grep -q 'no CACHEDIR.TAG' <<<"${out}" \
  || fail "没有说明它为什么不是候选：${out}"
[ -f "${work}/host/unlabelled/target/debug/deps/libstale.rlib" ] \
  || fail "无标签的树被动了；没有标签就没有证据，判定只能停在读数上"

# --- 8c) a cache at another name is a cache: the tag is the evidence ----------
# The candidate list used to be "directories named target that carry the tag",
# and the name is the part that is not evidence. Eleven real trees on this host
# sit outside it purely on that account (a measured ~46 GiB), so a run that
# reported only `caches=` said "this is the whole disk's worth of cache" while
# a measured 46 GiB of the same kind of thing was absent from every reading.
# Cargo's tag is what makes a directory a cache; `target` is only the name it
# uses by default.
#
# The tag is not the only witness, either. Its signature is the one the
# CACHEDIR.TAG convention publishes, so fontconfig and man carry it as well; a
# reading that counted those as cargo caches would be off by a category. Where
# the name is not `target`, cargo's own layout file is the second witness, and
# the decoy below is the case it excludes.
offband="${work}/host/offband"
mkdir -p "${offband}/debug/deps"
printf '%s\n' "${signature}" >"${offband}/CACHEDIR.TAG"
printf '{}\n' >"${offband}/.rustc_info.json"
printf 'same bytes\n' >"${offband}/debug/deps/liboffband.rlib"
touch -d '10 days ago' "${offband}/debug/deps/liboffband.rlib"
decoy="${work}/host/decoy"
mkdir -p "${decoy}"
printf '%s\n' "${signature}" >"${decoy}/CACHEDIR.TAG"
out="$(run_gc COGNEVA_TARGET_GC_PROFILE_TRIGGER_PCT=100 COGNEVA_TARGET_GC_TRIGGER_PCT=100)"
grep -q 'tag_reached=1' <<<"${out}" \
  || fail "不带 target 名字的 cargo 树没有进读数：$(grep -o 'tag_reached=[^ ]*' <<<"${out}")"
grep -q "${offband}" <<<"${out}" \
  || fail "按标签进来的那棵树没有被点名：${out}"
# The count alone would not do it: `tag_reached=0` has to mean "I looked there
# and found none", so the scope the walk covered travels with it, and it is the
# same scope `caches=` is counted on -- a narrowed run reads its own scope.
grep -q "scan=${work}/host~bound:" <<<"${out}" \
  || fail "读数没有带上它扫过的根；0 与「没扫过」就分不开了：$(grep -o 'scan=[^ ]*' <<<"${out}")"
if grep -q "${decoy}" <<<"${out}"; then
  fail "只有标签、不是 cargo 的目录被算成了 cargo 缓存：${out}"
fi
[ -f "${offband}/debug/deps/liboffband.rlib" ] \
  || fail "触发线以下动了按标签进来的树；读数不等于动作"

# --- 8d) and it leaves on exactly the same guards ----------------------------
# Being reachable is only half of it: a tree that is counted but never released
# is the defect this widening removes, not a smaller version of it. The fixture
# is a `--target-dir` tree (a name of its own), stale past the window, with no
# writer -- so a triggered run has to release it, and it has to keep the tag the
# way it does for a tree named `target`.
wide="${work}/wide"
mkdir -p "${wide}"
new_target_dir_tree() { # path, tag signature, layout file (yes/no)
  local root="$1"
  mkdir -p "${root}/debug/deps"
  printf '%s\n' "$2" >"${root}/CACHEDIR.TAG"
  if [ "$3" = yes ]; then printf '{}\n' >"${root}/.rustc_info.json"; fi
  printf 'same bytes\n' >"${root}/debug/deps/libstale.rlib"
  # A fresh artifact as well, so the cheap tier leaves something behind and the
  # profile tier has a directory to remove: without it the stale tier empties the
  # tree and the deepest tier never gets a chance to show itself.
  printf 'fresh\n' >"${root}/debug/deps/libfresh.rlib"
  touch -d '10 days ago' "${root}/CACHEDIR.TAG" "${root}/debug/deps/libstale.rlib"
}
dashdir="${wide}/ci-target"
new_target_dir_tree "${dashdir}" "${signature}" yes
out="$(env COGNEVA_HOST_WORK_ROOT="$work/host" COGNEVA_TARGET_GC_DELETE_UNDER="${wide}" \
  COGNEVA_TARGET_GC_STATE="$work/state-wide.json" \
  COGNEVA_TARGET_GC_PROFILE_TRIGGER_PCT=1 COGNEVA_TARGET_GC_TRIGGER_PCT=1 COGNEVA_TARGET_GC_FLOOR_PCT=0 \
  bash "${gc_run}" 2>&1)"
grep -q "releasing ${dashdir}: ${dashdir}/debug (full rebuild of this tree)" <<<"${out}" \
  || fail "按标签进来的树没有走到最深的一档；看得到却放不掉，正是这次要修的那件事：${out}"
[ -d "${dashdir}/debug" ] && fail "按标签进来的树没有被释放"
[ -f "${dashdir}/CACHEDIR.TAG" ] || fail "按标签进来的树释放后连缓存标签都没了"
grep -q 'tag_reached=1' <<<"${out}" \
  || fail "按标签进来的树没有记在 tag_reached 这一格：$(grep -o 'tag_reached=[^ ]*' <<<"${out}")"
grep -q "scan=${wide}~bound:" <<<"${out}" \
  || fail "收窄的运行没有带上它自己的界：$(grep -o 'scan=[^ ]*' <<<"${out}")"

# A tree the tag walk finds inside another candidate is that candidate's bytes:
# the profile tier of the outer one takes the inner one with it, and one cache
# counted twice makes the floor arithmetic believe there are two.
outer="${wide}/outer"
inner="${outer}/nested"
new_target_dir_tree "${outer}" "${signature}" yes
new_target_dir_tree "${inner}" "${signature}" yes
out="$(env COGNEVA_HOST_WORK_ROOT="$work/host" COGNEVA_TARGET_GC_DELETE_UNDER="${wide}" \
  COGNEVA_TARGET_GC_STATE="$work/state-wide-dry.json" COGNEVA_TARGET_GC_DRY_RUN=1 \
  COGNEVA_TARGET_GC_TRIGGER_PCT=70 COGNEVA_TARGET_GC_FLOOR_PCT=50 bash "${gc_run}" 2>&1)"
grep -q "candidate ${outer}:" <<<"${out}" \
  || fail "外层候选没有进计划：${out}"
if grep -q "candidate ${inner}:" <<<"${out}"; then
  fail "嵌在候选里的树被单独算了一次；一份缓存被数成两份，地板算术就错了：${out}"
fi

# --- 9) what a run reaches, and what it may touch ----------------------------
# Two properties that pull against each other, so they are asserted together.
#
# It reaches caches the anchor root does not sit above: a second checkout beside
# this one rather than under it is why this changed -- one under $HOME grew to
# 146 GiB with no reading ever naming it, because the enumeration started at a
# directory someone had named rather than at the file system the water level was
# read from. So a cache moved out to `${work}/reach` has to be released while
# the anchor root is still `${work}/host`.
#
# And it touches nothing outside its bound: an enumeration that follows the
# filesystem must not make a redirected run able to release the machine it runs
# on. The bound says `${work}/reach` here, so a cache at `${work}/far` must come
# back untouched and must not even be enumerated -- "there is none" and "there
# is one this run may not reach" have to stay different readings, and the run
# says which one it is in.
new_tree reach "${signature}" >/dev/null
new_tree far "${signature}" >/dev/null
mkdir -p "${work}/reach" "${work}/far"
mv "${work}/host/reach" "${work}/reach/elsewhere"
mv "${work}/host/far" "${work}/far/beyond"
elsewhere="${work}/reach/elsewhere/target"
beyond="${work}/far/beyond/target"
out="$(env COGNEVA_HOST_WORK_ROOT="$work/host" COGNEVA_TARGET_GC_DELETE_UNDER="${work}/reach" \
  COGNEVA_TARGET_GC_STATE="$work/state-bound.json" \
  COGNEVA_TARGET_GC_PROFILE_TRIGGER_PCT=1 COGNEVA_TARGET_GC_TRIGGER_PCT=1 COGNEVA_TARGET_GC_FLOOR_PCT=0 bash "${gc_run}" 2>&1)"
grep -q "releasing ${elsewhere}: ${elsewhere}/debug (full rebuild of this tree)" <<<"${out}" \
  || fail "锚点根之外的缓存没有被当成候选；枚举仍然从一个被命名的目录出发：${out}"
[ -d "${elsewhere}/debug" ] && fail "锚点根之外的缓存没有走到最深的一档"
[ -f "${elsewhere}/CACHEDIR.TAG" ] || fail "释放后连缓存标签都没了"
if grep -q "${beyond}" <<<"${out}"; then
  fail "界外的缓存出现在了这次运行的读数里；它根本不该被枚举：${out}"
fi
[ -f "${beyond}/debug/deps/libstale.rlib" ] \
  || fail "界外的缓存被动了；一次被收窄的运行把手伸出了它的界"
grep -q 'releases only under' <<<"${out}" \
  || fail "收窄的运行没有说明它只在界内释放：${out}"

# --- 10) the run leaves its own reading ---------------------------------------
state="$(cat "$work/state.json")"
for key in outcome used_pct_before used_pct_after released_bytes gap_pct rev rev_state script; do
  grep -q "\"${key}\":" <<<"${state}" || fail "状态文件里没有 ${key}：${state}"
done

# --- 11) the carrier: a timer, wired from computed paths ---------------------
# The reclaimer is only worth anything if something runs it. The unit is
# generated rather than kept as a file, because a unit file with a path in it is
# a path someone has to keep true by hand; systemctl is stubbed here so that
# this asserts the wiring without enabling anything on the machine running the
# test.
installer="${repo}/deploy/scripts/install-host-target-gc.sh"
stub="${work}/bin"
mkdir -p "${stub}"
cat >"${stub}/systemctl" <<EOF
#!/usr/bin/env bash
printf '%s\n' "\$*" >>"${work}/systemctl.calls"
case "\$*" in
*is-active*) echo active ;;
esac
EOF
chmod +x "${stub}/systemctl"

install() { # work root (empty: let it derive one)
  PATH="${stub}:${PATH}" XDG_CONFIG_HOME="${work}/config" \
    bash "${installer}" ${1:+"$1"} 2>&1
}
out="$(install "${work}/host")" || fail "安装脚本没跑通：${out}"
unit="${work}/config/systemd/user/cogneva-host-target-gc"
[ -f "${unit}.service" ] || fail "没有生成 ${unit}.service"
[ -f "${unit}.timer" ] || fail "没有生成 ${unit}.timer"
grep -q -F "ExecStart=${repo}/deploy/scripts/host-target-gc.sh" "${unit}.service" \
  || fail "服务没有指向本检出里的回收脚本：$(cat "${unit}.service")"
grep -q -F "Environment=COGNEVA_HOST_WORK_ROOT=${work}/host" "${unit}.service" \
  || fail "工作根没有写进服务环境：$(cat "${unit}.service")"
grep -q 'OnCalendar=' "${unit}.timer" || fail "定时器没有排期"
grep -q 'Persistent=true' "${unit}.timer" || fail "停机错过的运行不会被补上"
calls="$(cat "${work}/systemctl.calls")"
grep -q 'daemon-reload' <<<"${calls}" || fail "改了 unit 没有 daemon-reload：${calls}"
grep -q 'enable --now cogneva-host-target-gc.timer' <<<"${calls}" \
  || fail "定时器没有被启用：${calls}"
grep -q 'list-timers' <<<"${calls}" \
  || fail "启用之后没有回读排期；「启用」与「下一次会跑」不是同一句话：${calls}"

# The work root is the checkout's parent when the caller does not name one, and
# it is never guessed from a literal.
out="$(install "")" || fail "不给工作根时安装脚本没跑通：${out}"
grep -q -F "Environment=COGNEVA_HOST_WORK_ROOT=$(dirname "${repo}")" "${unit}.service" \
  || fail "不给工作根时没有落回检出的上一级：$(cat "${unit}.service")"

for bad in "relative/root" "${work}/not-there"; do
  if out="$(install "${bad}")"; then
    fail "工作根是 ${bad} 时仍然装上了；它会去删一个没验证过的目录：${out}"
  fi
done

# --- 10b) the expensive tier has its own water level -------------------------
# Releasing the profile directory deletes the artifacts the next build needs, so
# it costs a full rebuild of every tree it touches. That is a different decision
# from "the disk is above the ordinary trigger", and it gets its own line: the
# cheap tiers run at 70%, the destructive one waits for 85%.
#
# What matters as much as the withholding is the ending: a run that stopped short
# because a tier was held back must not read like a run that ran out of things to
# release. `gap_pct` alone cannot tell those apart, so the reading names the tier
# and the level it is waiting for.
defer_tree="$(new_tree defer "${signature}")"
cat >"${work}/reader-80" <<'EOF'
#!/usr/bin/env bash
echo '800000 80'
EOF
chmod +x "${work}/reader-80"
out="$(run_gc COGNEVA_TARGET_GC_DISK_READER="${work}/reader-80" \
  COGNEVA_TARGET_GC_TRIGGER_PCT=70 COGNEVA_TARGET_GC_FLOOR_PCT=50)"
grep -q 'deferring the profile tier' <<<"${out}" \
  || fail "80% 时没有把破坏性的一档推迟：${out}"
grep -q 'deferred_tier=profile deferred_need_pct=85' <<<"${out}" \
  || fail "结局读不出推迟了哪一档、那一档的门槛是多少：${out}"
grep -q 'outcome=floor_unreachable' <<<"${out}" \
  || fail "推迟之后的结局不是 floor_unreachable：${out}"
grep -q "was deferred" <<<"${out}" \
  || fail "够不到地板的理由没说是被推迟了，读起来像「缓存不是原因」：${out}"
[ -d "${defer_tree}/debug" ] \
  || fail "80% 时仍然删了 profile 目录；破坏性的一档没有等自己的水位"
[ -f "${defer_tree}/debug/deps/libfresh.rlib" ] \
  || fail "推迟 profile 时连刚写过的产物都没了"
[ -d "${defer_tree}/debug/incremental" ] && fail "便宜的那几档在推迟 profile 档时反而不跑了"
grep -q '"deferred_tier":"profile"' <<<"$(cat "${work}/state.json")" \
  || fail "状态文件里没有记下被推迟的那一档：$(cat "${work}/state.json")"
grep -q '"deferred_need_pct":85' <<<"$(cat "${work}/state.json")" \
  || fail "状态文件里没有记下那一档的门槛：$(cat "${work}/state.json")"

# And above its own line it does run -- the point is a separate decision, not a
# tier that never fires.
defer_tree="$(new_tree defer "${signature}")"
cat >"${work}/reader-90" <<'EOF'
#!/usr/bin/env bash
echo '900000 90'
EOF
chmod +x "${work}/reader-90"
out="$(run_gc COGNEVA_TARGET_GC_DISK_READER="${work}/reader-90" \
  COGNEVA_TARGET_GC_TRIGGER_PCT=70 COGNEVA_TARGET_GC_FLOOR_PCT=50)"
grep -q 'deferred_tier= deferred_need_pct=' <<<"${out}" \
  || fail "90% 时仍报有档位被推迟，可这一档明明跑过了：${out}"
[ -d "${defer_tree}/debug" ] && fail "90% 时破坏性的一档没有跑；门槛设了却永远不触发等于没有这一段"

# --- 10c) superseded generations are released, the newest is kept ------------
# Cargo names an artifact <stem>-<16 hex> and, when anything upstream changes,
# writes a new hash beside the old one instead of over it. The old file can never
# be hit by a build again. Keeping the newest generation per stem is what makes
# this a release rather than a rebuild: it only ever removes what the next build
# could not use.
gen_tree="$(new_tree gen "${signature}")"
gen_deps="${gen_tree}/debug/deps"
now_epoch="$(date +%s)"
for spec in "alpha aaaaaaaaaaaaaaaa 7200" "alpha bbbbbbbbbbbbbbbb 0" \
  "beta cccccccccccccccc 7200" "beta dddddddddddddddd 0"; do
  set -- ${spec}
  for ext in rlib d; do
    printf 'artifact\n' >"${gen_deps}/lib$1-$2.${ext}"
    touch -d "@$((now_epoch - $3))" "${gen_deps}/lib$1-$2.${ext}"
  done
done
out="$(run_gc COGNEVA_TARGET_GC_DISK_READER="${work}/reader-80" \
  COGNEVA_TARGET_GC_TRIGGER_PCT=70 COGNEVA_TARGET_GC_FLOOR_PCT=50)"
grep -q 'superseded generation file(s)' <<<"${out}" \
  || fail "旧代产物一档没有跑：${out}"
[ -e "${gen_deps}/libalpha-aaaaaaaaaaaaaaaa.rlib" ] \
  && fail "同一 stem 的旧代产物没被释放；它会一直留在盘上"
[ -e "${gen_deps}/libalpha-aaaaaaaaaaaaaaaa.d" ] \
  && fail "旧代产物只删了一半，依赖文件是同一代的另一半"
[ -e "${gen_deps}/libbeta-cccccccccccccccc.rlib" ] \
  && fail "第二个 stem 的旧代产物没被释放"
for kept in libalpha-bbbbbbbbbbbbbbbb.rlib libbeta-dddddddddddddddd.rlib; do
  [ -f "${gen_deps}/${kept}" ] \
    || fail "最新的一代被删了（${kept}）；下一次构建会变成全量重编"
done
# Keeping zero generations deletes the artifacts the next build needs, which is
# the destructive tier under another name and without its water level.
if out="$(run_gc COGNEVA_TARGET_GC_GENERATIONS_KEEP=0 COGNEVA_TARGET_GC_PROFILE_TRIGGER_PCT=100 COGNEVA_TARGET_GC_TRIGGER_PCT=100)"; then
  fail "保留零代仍然跑完了；那等于悄悄把破坏性的一档接到了便宜的梯子上"
fi
grep -q 'keeping zero generations deletes the artifacts' <<<"${out}" \
  || fail "拒绝保留零代时没有说清理由：${out}"

run_rate_gc() { # root state disk_reader rate_reader
    local root="$1" state="$2" disk="$3" rate="$4"
    env COGNEVA_HOST_WORK_ROOT="${root}" COGNEVA_TARGET_GC_DELETE_UNDER="${root}" \
        COGNEVA_TARGET_GC_STATE="${state}" COGNEVA_TARGET_GC_DISK_READER="${disk}" \
        COGNEVA_TARGET_GC_RATE_READER="${rate}" \
        COGNEVA_TARGET_GC_TRIGGER_PCT=70 COGNEVA_TARGET_GC_FLOOR_PCT=50 \
        bash "${gc_run}" 2>&1
}

# --- 10d) rate brake: below water trigger, dirty / IO / write rate can still trip -
# The disk water level is a lagging brake: a write storm can fill the dirty budget
# long before the usage percentage moves. The rate brake reads PSI io, Dirty_bytes
# and write throughput; its limits come from the kernel dirty watermarks and expiry
# window, not from a hand-picked constant. Unreadable readings are reported, not zeroed.
rate_reader="${work}/reader-60"
cat >"${rate_reader}" <<'EOF'
#!/usr/bin/env bash
echo '600000 60'
EOF
chmod +x "${rate_reader}"

rate_tree="$(new_tree rate-brake "${signature}")"
rt="${work}/rate-trigger"
cat >"${rt}" <<EOF
#!/usr/bin/env bash
if [ -e "${work}/rate-trigger.fired" ]; then echo '0 100 1000 500 0 30'; else : >"${work}/rate-trigger.fired"; echo '100 100 1000 500 0 30'; fi
EOF
chmod +x "${rt}"
out="$(run_rate_gc "$(dirname "${rate_tree}")" "${work}/state-rate-1.json" "${rate_reader}" "${rt}")"
grep -q 'outcome=rate_brake' <<<"${out}" || fail "盘水位未到但 IO 满格/脏页/写率越界时没有报 rate_brake：${out}"
grep -q 'rate brake: .*io_stall' <<<"${out}" || fail "rate brake 没有点名触发维度：${out}"
grep -q 'rate brake: .*io=100%' <<<"${out}" || fail "读数里没有速率原始值：${out}"
[ -f "${rate_tree}/debug/deps/libstale.rlib" ] && fail "rate_brake 触发后没有真的释放缓存"
[ -f "${rate_tree}/debug/deps/libfresh.rlib" ] || fail "rate_brake 清除后仍然继续删；触发清除就该停"
[ -d "${rate_tree}/debug/incremental" ] || fail "rate_brake 清除后仍动了下一档"

# The same write bytes below the derived limit do not trip; raising them past
# (dirty_limit - dirty_background) / dirty_expire_secs does. The threshold is
# read from the limit fields, not a constant in the script.
rate_tree="$(new_tree rate-low "${signature}")"
low="${work}/rate-low"; high="${work}/rate-high"
cat >"${low}" <<'EOF'
#!/usr/bin/env bash
echo '0 100 1000 500 10 10'
EOF
cat >"${high}" <<'EOF'
#!/usr/bin/env bash
echo '0 100 1000 500 60 10'
EOF
chmod +x "${low}" "${high}"
out="$(run_rate_gc "$(dirname "${rate_tree}")" "${work}/state-rate-2.json" "${rate_reader}" "${low}")"
grep -q 'outcome=below_trigger' <<<"${out}" || fail "写率低于导出界时误触发：${out}"
[ -f "${rate_tree}/debug/deps/libstale.rlib" ] || fail "低于导出界时删了文件"
out="$(run_rate_gc "$(dirname "${rate_tree}")" "${work}/state-rate-3.json" "${rate_reader}" "${high}")"
grep -q 'outcome=rate_brake' <<<"${out}" || fail "写率超过导出界没有触发 rate_brake：${out}"
grep -q 'rate_trigger=write_rate' <<<"${out}" || fail "写率触发维度没点名：${out}"
grep -q 'rate_limit_bps=50' <<<"${out}" || fail "写率界不是由水位与 expiry 导出的：${out}"

# Dirty bytes at the kernel watermark also trips.
rate_tree="$(new_tree rate-dirty "${signature}")"
dirty_rt="${work}/rate-dirty-reader"
cat >"${dirty_rt}" <<'EOF'
#!/usr/bin/env bash
echo '0 1000 1000 500 0 10'
EOF
chmod +x "${dirty_rt}"
out="$(run_rate_gc "$(dirname "${rate_tree}")" "${work}/state-rate-4.json" "${rate_reader}" "${dirty_rt}")"
grep -q 'outcome=rate_brake' <<<"${out}" || fail "Dirty_bytes 到 watermark 没有触发 rate_brake：${out}"
grep -q 'rate_trigger=.*dirty_watermark' <<<"${out}" || fail "dirty 触发维度没点名：${out}"

# Unreadable rate fields are reported, never folded to zero; the disk run stays
# below_trigger and deletes nothing.
rate_tree="$(new_tree rate-unread "${signature}")"
unread_io="${work}/rate-unread-io"
cat >"${unread_io}" <<'EOF'
#!/usr/bin/env bash
echo '- 100 1000 500 - 10'
EOF
chmod +x "${unread_io}"
out="$(run_rate_gc "$(dirname "${rate_tree}")" "${work}/state-rate-5.json" "${rate_reader}" "${unread_io}")"
grep -q 'outcome=below_trigger' <<<"${out}" || fail "读数不可读时误触发：${out}"
grep -q 'rate_unread=.*io_unread' <<<"${out}" || fail "不可读的 PSI 没被报成 io_unread：${out}"
grep -q 'rate_unread=.*bps_unread' <<<"${out}" || fail "写率不可读没被报成 bps_unread：${out}"
python3 - "${work}/state-rate-5.json" <<'PY' || fail "状态文件把不可读的速率读数写成 0/null 时没有交代"
import json, sys
state = json.load(open(sys.argv[1]))
assert "io_unread" in state.get("rate_unread", ""), state
assert state.get("rate_write_bps") is None, state
PY
[ -f "${rate_tree}/debug/deps/libstale.rlib" ] || fail "不可读的速率读数触发了删除"

# A failing reader is named reader_failed instead of silently disabling the brake.
failing="${work}/rate-failing"
cat >"${failing}" <<'EOF'
#!/usr/bin/env bash
exit 1
EOF
chmod +x "${failing}"
out="$(run_rate_gc "$(dirname "${rate_tree}")" "${work}/state-rate-6.json" "${rate_reader}" "${failing}")"
grep -q 'outcome=below_trigger' <<<"${out}" || fail "rate reader 失败时没有安全停下：${out}"
grep -q 'rate_unread=reader_failed' <<<"${out}" || fail "rate reader 失败没报 reader_failed：${out}"

# --- 11) only the committed version of this file may delete -------------------
# The unit runs the file straight out of the checkout, so an edit in progress is
# the code that runs -- on the day the disk is full enough to delete. Two cases
# are asserted with the same tree: committed, the run releases; one line appended
# to the copy, the run releases nothing and says why. The third case is a copy
# with no repo around it: it cannot say which version it is, and "cannot tell" is
# not "trusted".
gate_tree="$(new_tree gate "${signature}")"
gate_reader="${work}/gate-reader"
cat >"${gate_reader}" <<EOF
#!/usr/bin/env bash
# Above the trigger while the stale artifact is there, below the floor once a
# run has removed it -- so "the reading moved" is this fixture's evidence that
# something was actually released.
if [ -e "${gate_tree}/debug/deps/libstale.rlib" ]; then echo '900000 90'; else echo '400000 40'; fi
EOF
chmod +x "${gate_reader}"

out="$(run_gc COGNEVA_TARGET_GC_DISK_READER="${gate_reader}" \
  COGNEVA_TARGET_GC_TRIGGER_PCT=70 COGNEVA_TARGET_GC_FLOOR_PCT=50)"
grep -q 'outcome=released' <<<"${out}" || fail "提交过的版本没有动手：${out}"
grep -q 'rev_state=committed' <<<"${out}" || fail "读数里没有说这是提交过的版本：${out}"
grep -q 'rev=[0-9a-f]\{12\}' <<<"${out}" || fail "读数里没有版本号：${out}"
grep -q 'script=[0-9a-f]\{12\}' <<<"${out}" || fail "读数里没有脚本自身的哈希：${out}"
[ -f "${gate_tree}/debug/deps/libstale.rlib" ] \
  && fail "报 released 但过期产物还在；读数与动作不一致"

gate_tree="$(new_tree gate "${signature}")"
printf '\n# an edit nobody committed\n' >>"${gc_run}"
out="$(run_gc COGNEVA_TARGET_GC_DISK_READER="${gate_reader}" \
  COGNEVA_TARGET_GC_TRIGGER_PCT=70 COGNEVA_TARGET_GC_FLOOR_PCT=50)"
grep -q 'outcome=script_unverified' <<<"${out}" \
  || fail "改过还没提交的脚本仍然动手了：${out}"
grep -q 'rev_state=modified' <<<"${out}" || fail "没有说明它为什么不动手：${out}"
# It stopped before enumerating anything, so it has not found that no tree was
# blocked -- it has not looked. A count of 0 here would be the unmeasured zero
# this whole field exists to keep out of the ending.
grep -q 'left_alone=-' <<<"${out}" \
  || fail "没走完候选枚举的运行报了被挡住的树数；没看过不等于零棵：${out}"
python3 - "${work}/state.json" <<'PY' || fail "没看过的那一趟把 left_alone 写成了观测值（0 会被读成「每棵树都够得到」）"
import json, sys
state = json.load(open(sys.argv[1]))
assert state.get("left_alone") is None, state
PY
[ -f "${gate_tree}/debug/deps/libstale.rlib" ] \
  || fail "改过的脚本删了文件；删除路径必须只跑提交过的版本"
[ -f "${gate_tree}/debug/incremental/x/dep-graph.bin" ] \
  || fail "改过的脚本动了第二档"
# A dry run releases nothing, so it still answers with the plan -- and the plan
# carries the version it would run under.
out="$(run_gc COGNEVA_TARGET_GC_DRY_RUN=1 COGNEVA_TARGET_GC_DISK_READER="${gate_reader}" \
  COGNEVA_TARGET_GC_TRIGGER_PCT=70 COGNEVA_TARGET_GC_FLOOR_PCT=50)"
grep -q 'outcome=planned' <<<"${out}" || fail "dry run 被身份门挡掉了：${out}"
grep -q 'rev_state=modified' <<<"${out}" || fail "dry run 的计划没有带上版本身份：${out}"

plain="${work}/plain"
mkdir -p "${plain}"
cp "${gc}" "${plain}/host-target-gc.sh"
out="$(env COGNEVA_HOST_WORK_ROOT="$work/host" COGNEVA_TARGET_GC_STATE="$work/state.json" \
  COGNEVA_TARGET_GC_DISK_READER="${gate_reader}" COGNEVA_TARGET_GC_TRIGGER_PCT=70 \
  COGNEVA_TARGET_GC_FLOOR_PCT=50 bash "${plain}/host-target-gc.sh" 2>&1)"
grep -q 'outcome=script_unverified' <<<"${out}" \
  || fail "读不出身份的脚本仍然动手了；读不到不等于可信：${out}"
grep -q 'rev_state=norepo' <<<"${out}" || fail "没有说出读不出身份的原因：${out}"
[ -f "${gate_tree}/debug/deps/libstale.rlib" ] \
  || fail "读不出身份的脚本删了文件"

echo "PASS: 工作根不猜、锚点根之外的缓存也够得到、被收窄的运行不越界且说明了自己、低于触发线不动手但照样点名它能看到什么、四档按序升级并在地板停手、破坏性的一档等自己的水位且结局读得出推迟了谁、同一 stem 只留最新一代、释放过的树下次仍是候选、名字不够格不当候选、无标签的缓存类树只读数不动手、别的名字下带标签的 cargo 树被当成候选且在触发时释放、嵌在候选里的树不重复计数、读数和它的扫描范围一起走、只有标签不算 cargo、构建中的树按进程名与 fd 两条腿都挡住、无候选时报「缓存不是原因」、dry run 在任何水位都给计划且不删也不报别人的流量、计划不覆盖上一次真运行的读数（状态属于运行）、每次运行都留下自己的读数、只有提交过的版本才动手（改过的与读不出身份的都不删）、载体是算出来的定时器且启用后回读排期"
