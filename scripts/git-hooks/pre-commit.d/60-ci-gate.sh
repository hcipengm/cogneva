#!/usr/bin/env bash
# Say whether a commit's bytes carry a local full-run stamp. Never refuse.
#
# The rule since 2026-12-12: the full suite runs on GitHub Actions, not on the
# host; the host keeps its resources for editing. This hook still reads the
# local stamp (a by-product of `deploy/scripts/check-before-push.sh`, which is
# now an on-demand way to reproduce CI locally), and says what it says -- judged
# (0), not judged or changed since (0, named), cannot tell (0, named). It never
# refuses: the push does not require the stamp any more either.
#
# Why it still exists: a session that commits sees, at that moment, whether the
# bytes it is about to commit were ever run through the full suite locally. That
# is information, not a gate -- CI is the authority.
set -u

top="$(git rev-parse --show-toplevel 2>/dev/null)" || top=""
gate="deploy/scripts/check-before-push.sh"

if [ -z "$top" ] || [ ! -f "$top/$gate" ]; then
    printf 'pre-commit（CI 判据）: 这棵树里没有 %s，这一条不适用\n' "$gate" >&2
    exit 0
fi

# The commit asks a different question than the push: "are the bytes I am about
# to commit judged green", not "is HEAD judged green". At commit time the edit is
# still in the working tree, so a HEAD-keyed stamp can never answer it -- and it
# is worse than silence, because a stamp taken on a clean tree keeps answering
# "yes" while the tree changes under it. `--status-content` keys the stamp on the
# bytes the working tree would commit. Trees whose gate predates that question
# are asked the old one, so a checkout in the middle of the rollout is not made
# worse: probe the script's bytes, never run an unknown flag (an older gate runs
# the whole suite on an unrecognised argument).
status_flag=--status
grep -q -- '--status-content' "$top/$gate" && status_flag=--status-content

out="$(
    cd "$top" || exit 1
    bash "$gate" "$status_flag" 2>&1
)"
rc=$?
case "$rc" in
0)
    printf 'pre-commit（CI 判据）: %s\n' "$(printf '%s' "$out")" >&2
    exit 0
    ;;
1)
    printf '%s\n' "$out" >&2
    printf 'pre-commit（CI 判据）: 这棵树的这份字节没有本机整跑的戳，这一笔照常提交。\n' >&2
    printf '  全量判据在 GitHub Actions（fmt/check/clippy/test 与 static+services 脚本格），\n' >&2
    printf '  self-hosted 格由平台宿主判；本机整跑（bash deploy/scripts/check-before-push.sh）\n' >&2
    printf '  是按需复现 CI 用的，不再是提交或推送的前提。\n' >&2
    exit 0
    ;;
*)
    printf 'pre-commit（CI 判据）: 这一条今天判不了（门退出码 %s），不拦 —— CI 仍会判推上去的树\n' \
        "$rc" >&2
    exit 0
    ;;
esac
