#!/bin/bash
set -euo pipefail
umask 077
mkdir "$1/packaging"
cp packaging/{setup,sign}-updates.sh "$1/packaging/"
cd "$1"
touch packaging/update-key.b64
gh() {
    case "$1 $2" in
        "auth status")
            echo auth >> calls
            [[ -z ${logged_out:-} ]] || return 1
            # Simulate an in-place edit while Bash is waiting for GitHub.
            local script
            script=$(<packaging/setup-updates.sh)
            printf '#%27s\n%s\n' '' "$script" > packaging/setup-updates.sh ;;
        "auth login") echo login >> calls; return 1 ;;
        "secret list") printf '%s' "${existing_secret:-}" ;;
        "secret set") [[ $3 == JITSI_UPDATE_SIGNING_KEY ]] && cat > test-key ;;
        *) return 1 ;;
    esac
}
{ declare -f gh; cat packaging/setup-updates.sh; } > packaging/login.sh
mv packaging/login.sh packaging/setup-updates.sh
if logged_out=1 bash packaging/setup-updates.sh </dev/null >/dev/null 2>&1; then exit 1; fi
[[ $(cat calls) == auth ]]
if existing_secret=JITSI_UPDATE_SIGNING_KEY bash packaging/setup-updates.sh 2>/dev/null; then exit 1; fi
[[ ! -e test-key ]]
bash packaging/setup-updates.sh >/dev/null
before=$(cat calls)
logged_out=1 bash packaging/setup-updates.sh >/dev/null
[[ $(cat calls) == "$before" ]]
printf linux > Jitsi-Native-Linux-x86_64.tar.gz
printf mac > Jitsi-Native-Monterey-x86_64.dmg
if JITSI_UPDATE_SIGNING_KEY="" bash packaging/sign-updates.sh v1.2.3 2>/dev/null; then exit 1; fi
if JITSI_UPDATE_SIGNING_KEY=$(openssl genpkey -algorithm ML-DSA-65) \
    bash packaging/sign-updates.sh v1.2.3 >/dev/null 2>&1; then exit 1; fi
JITSI_UPDATE_SIGNING_KEY=$(cat test-key) bash packaging/sign-updates.sh v1.2.3-dev.42
