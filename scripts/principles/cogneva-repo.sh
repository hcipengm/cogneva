#!/usr/bin/env bash
# 这一份脑仓读它的读数时，cogneva 检出在哪。
#
# 为什么要收敛成一个函数：同一个答案此前散在十几处，写的是
# `COGNEVA_REPO:-$HOME/work/cogneva`。那个兜底是**一台机器的布局**，不是规则——
# 换一台机器（`<parent>/<另一棵树>` 与 `<parent>/cogneva` 并排，是两台机器上
# 共同的布局）它就读不到，于是投影被生成成整列 `unsettled:repo_absent`、提交被拒、
# 十几份用例报红，而每一处都红在同一个原因上，却看起来像十几个毛病。
#
# 按序三种来源：
#   1. `$COGNEVA_REPO`——调用者显式钉的那一份（CI、夹具、别人的机器）。
#   2. 与脑仓并排的那一份——`cogneva-repo.sh` 所在仓的上一级再进 `cogneva`。
#   3. `$HOME/work/cogneva`——旧机器上的布局，留作最后一试，不再当默认。
#
# 「读不到」与「读到的是一份 cogneva」要分得开：**猜出来的候选**只有同时有 `Cargo.toml`
# 与 `crates/` 才算一个检出。一个空目录、或者一个别的仓，都不算——拿它去读只会生成一份
# 每列都是空白的读数，而那份读数看起来和「每一条都没有门」完全一样。显式钉的那一份
# （规则 1）不套这条闸：夹具与 CI 会点名一个只放被读文件的最小目录，把校验套上去等于
# 把「调用者的话」悄悄换成这台机器上的真仓。
#
# 读不到时**仍然印出最后试过的那条**并退 1：调用方要能把「这一读没量到」与「量到了、
# 是绿的」分开说，而绝大多数调用方今天只是把值赋给一个变量。退 1 是给将来那句
# 「这一格没判成」留的入口，不是要求每个调用方现在就分支。
# 提交钩子在哪：**克隆自己带了就用它自己的**（公开仓里的 `scripts/git-hooks`），
# 没带才退到私有仓里那份过渡副本。钩子守哪棵树就该住在哪棵树里；私有副本留着只是为了
# 还没把这一份搬上 main 的克隆，搬上去之后这条回落就再也不会被走到。
cogneva_hooks_dir() {
    local clone here
    clone="$(cogneva_repo_path 2>/dev/null)" || clone=""
    if [ -n "$clone" ] && [ -d "$clone/scripts/git-hooks" ]; then
        printf '%s\n' "$clone/scripts/git-hooks"
        return 0
    fi
    here="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)" || return 1
    if [ -d "$here/scripts/hooks/cogneva-tree" ]; then
        printf '%s\n' "$here/scripts/hooks/cogneva-tree"
        return 0
    fi
    return 1
}

# 私有树那两个钩子（pre-commit / commit-msg）的定位住在私有树自己那一份里：它点的是
# 私有树里的目录名，公开树里没有那个目录，抄过来只会得到一个永远走不到的分支，
# 还要在公开树里写下私有树的名字。公开树自己的钩子就在 `scripts/git-hooks/`。

cogneva_repo_path() {
    local here candidate
    # 调用者点名的那一份**不校验**：`Cargo.toml` + `crates/` 这条闸是给「猜」用的，
    # 用来挡住空目录与别的仓被当成检出；而夹具、CI、别人的机器上的显式值可以是任何
    # 形状（`COGNEVA_REPO=<夹具根>` 是若干读数测试的注入方式）。把校验也套在它头上，
    # 显式值就被静默换成这台机器上的真仓，夹具读到的是一棵真树——两格断言当场红，
    # 而红的原因是「调用者的话被忽略了」（2026-11-11 实测：helm-ownership 与
    # notification-delivery 两份读数测试）。
    if [ -n "${COGNEVA_REPO:-}" ]; then
        (cd "$COGNEVA_REPO" 2>/dev/null && pwd) || printf '%s\n' "$COGNEVA_REPO"
        return 0
    fi
    here="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)" || here="$PWD"
    # 这一份读法自己就住在一个 cogneva 检出里时，那个检出就是答案。脑仓没有
    # `Cargo.toml`/`crates/`，所以这条只在公开仓那一份上成立；没有它，从公开仓里
    # 调用会去找「与脑仓并排」的那一份，于是读的是另一棵树——读数绿/红都对不上这一棵。
    if [ -f "$here/Cargo.toml" ] && [ -d "$here/crates" ]; then
        (cd "$here" && pwd)
        return 0
    fi
    for candidate in "$here/../cogneva" "$HOME/work/cogneva"; do
        [ -n "$candidate" ] || continue
        if [ -f "$candidate/Cargo.toml" ] && [ -d "$candidate/crates" ]; then
            (cd "$candidate" && pwd)
            return 0
        fi
    done
    printf '%s\n' "$HOME/work/cogneva"
    return 1
}
