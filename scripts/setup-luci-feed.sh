#!/usr/bin/env bash
# Maintainer-only, explicit one-time enrollment. Do not run in Actions.
set -euo pipefail
umask 077

fail() { echo "$1" >&2; exit 1; }
[[ -z ${GITHUB_ACTIONS:-} ]] || fail "仅在维护者本机执行"
for tool in gh openssl sha256sum git; do
    command -v "$tool" >/dev/null || fail "需要 GitHub CLI、OpenSSL、Git 和 sha256sum"
done
[[ $(gh api 'repos/{owner}/{repo}/pages' --jq .build_type 2>/dev/null) == workflow ]] ||
    fail "请先确认仓库并将 Pages 的发布来源设为 GitHub Actions"

# An explicit directory outside any checkout makes accidental commits less likely.
[[ $# == 1 && -d $1 ]] || fail "请指定已创建的私密备份目录"
backup=$(cd "$1" && pwd -P)
if git -C "$backup" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    fail "备份目录不能位于版本库内"
fi
key="$backup/luci-feed.pem"
names=$(gh api --paginate 'repos/{owner}/{repo}/actions/secrets' --jq '.secrets[].name' 2>/dev/null) || fail "无法检查仓库密钥"
if grep -qx LUCI_FEED_SIGNING_KEY <<< "$names"; then
    fail "仓库已配置签名密钥，不会覆盖"
fi
variables=$(gh api --paginate 'repos/{owner}/{repo}/actions/variables' --jq '.variables[].name' 2>/dev/null) || fail "无法检查仓库变量"
if grep -qx LUCI_FEED_KEY_SHA256 <<< "$variables"; then
    [[ -f $key && ! -L $key ]] || fail "已有公钥绑定，请使用原备份"
    expected=$(gh variable get LUCI_FEED_KEY_SHA256 2>/dev/null) || fail "无法读取公钥绑定"
else
    [[ ! -e $key && ! -L $key ]] || fail "备份文件已存在，不会替换"
    (set -o noclobber; openssl genrsa 4096 > "$key" 2>/dev/null) || fail "无法生成签名密钥"
    expected=
fi
digest=$(openssl pkey -in "$key" -pubout -passin pass: 2>/dev/null | sha256sum | cut -d' ' -f1) ||
    fail "无法核对公钥"
if [[ -n $expected ]]; then
    [[ $digest == "$expected" ]] || fail "备份与仓库绑定不匹配"
else
    printf '%s' "$digest" | gh variable set LUCI_FEED_KEY_SHA256 >/dev/null 2>&1 ||
        fail "公钥绑定失败，请保留备份"
fi
gh secret set LUCI_FEED_SIGNING_KEY < "$key" >/dev/null 2>&1 || fail "密钥配置失败，请用原目录重试"
echo "签名已配置，请妥善保管备份，并在 Actions 中手动运行 LuCI feed"
