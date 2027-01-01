#!/bin/bash
# Parse through exit before login so Bash never resumes at a stale file offset.
{
set +x
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
repo=MineTick/jitsi_native
public=packaging/update-key.b64
if [[ -L "$public" || -e "$public.tmp" ]]; then
    echo "Настройка прервана. Проверьте файлы $public и $public.tmp перед повторным запуском." >&2
    exit 1
fi
if [[ -s "$public" ]] && grep -q '[^[:space:]]' "$public"; then
    echo "Открытый ключ уже есть в проекте. Повторная настройка не нужна."
    echo "Для просмотра окна обновлений запустите qml6 tests/UpdatePreview.qml"
    exit 0
fi
if ! gh auth status --hostname github.com >/dev/null 2>&1; then
    if [[ ! -t 0 ]]; then
        echo "Для первого входа в GitHub запустите bash packaging/setup-updates.sh в обычном терминале." >&2
        exit 1
    fi
    echo "Войдите в GitHub под аккаунтом, который управляет секретами $repo."
    gh auth login --hostname github.com --web --skip-ssh-key
fi
existing=$(gh secret list --repo "$repo" --json name --jq '.[] | select(.name=="JITSI_UPDATE_SIGNING_KEY") | .name')
if [[ -n "$existing" ]]; then
    echo "Секрет уже есть в GitHub Actions. Восстановите $public из репозитория." >&2
    exit 1
fi

# Only the public key goes into the checkout. Never put the secret in argv.
key=$(openssl genpkey -algorithm ML-DSA-65)
der=$(printf '%s\n' "$key" | openssl pkey -pubout -outform DER | openssl base64 -A)
[[ -n "$der" ]]
set -C
printf '%s\n' "$der" > "$public.tmp"
printf '%s\n' "$key" | gh secret set JITSI_UPDATE_SIGNING_KEY --repo "$repo"
unset key
mv "$public.tmp" "$public"
echo "Секрет создан. Включите открытый ключ $public в коммит с обновлением клиента."
exit 0
}
